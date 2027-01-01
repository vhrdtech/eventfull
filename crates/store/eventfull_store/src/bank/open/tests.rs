use ww_tape::bank::{LevelsDef, LevelsDefOwned, SignalDefOwned, SignalLevels};
use ww_tape::levels::BankShape;

use shrink_wrap::prelude::*;

use super::*;

fn bank(signals: &[(u32, SignalLevels)]) -> OpenBank {
    let signal = |(width, levels): &(u32, SignalLevels)| SignalDefOwned {
        width: UNib32(*width),
        levels: *levels,
        type_name: String::new(),
        value_names: UNib32(0),
    };
    let def = LevelsDefOwned {
        signals: signals.iter().map(signal).collect(),
        scopes: Vec::new(),
        names: Vec::new(),
        value_names: Vec::new(),
        early: 0,
    };
    let bytes = def.to_ww_bytes_owned().expect("it encodes");
    let shape = BankShape::of(&LevelsDef::from_ww_bytes(&bytes).expect("it reads")).expect("a bank");
    OpenBank::new(Arc::new(Places::new(Arc::new(shape))), 0)
}

/// `n` changes as many ticks apart.
fn ticks_of(n: usize) -> i64 {
    i64::try_from(n).expect("few")
}

fn wires(n: usize) -> OpenBank {
    bank(&vec![(1, SignalLevels::Two); n])
}

fn push(bank: &mut OpenBank, signal: u32, tick: i64, value: u64) -> usize {
    bank.push(signal, (&[tick], Planes::of_value(&[value])), Instants::Settled).expect("in order")
}

/// Tick and value of every change of `signal`.
fn changes(bank: &OpenBank, signal: u32) -> Vec<(i64, u64)> {
    let runs = (0..).map_while(|i| bank.run(signal, i));
    runs.flat_map(|r| r.ticks().iter().copied().zip(r.levels().value.iter().copied())).collect()
}

/// What the counts of `bank` are when counted anew.
fn check_counts(bank: &OpenBank) {
    let changes: usize = bank.open.iter().map(|o| o.changes()).sum();
    assert_eq!(bank.changes, changes, "the changes");
    let bytes: usize = bank.open.iter().map(|o| SIGNAL_BYTES + o.bytes_from(0)).sum();
    assert_eq!(bank.bytes, bytes, "the bytes");
}

#[test]
fn the_first_level_at_the_start_is_no_change() {
    let mut bank = wires(2);
    assert_eq!(push(&mut bank, 0, 0, 1), 0, "it says what the signal is");
    assert_eq!(bank.level(0).map(|l| l.value.to_vec()), Some(vec![1]));
    assert!(bank.level(1).is_none(), "nobody said it");
    assert_eq!(push(&mut bank, 0, 5, 1), 0, "the same level");
    assert_eq!(push(&mut bank, 0, 9, 0), 1);
    assert_eq!(changes(&bank, 0), [(9, 0)]);
    check_counts(&bank);
}

#[test]
fn an_instant_settles_and_keeps_a_pulse_of_no_length() {
    let mut bank = bank(&[(8, SignalLevels::Two)]);
    push(&mut bank, 0, 0, 1);
    for value in [2, 3, 4] {
        push(&mut bank, 0, 5, value);
    }
    assert_eq!(changes(&bank, 0), [(5, 4)], "the last one of a tick");
    for value in [6, 7, 4] {
        push(&mut bank, 0, 8, value);
    }
    assert_eq!(changes(&bank, 0), [(5, 4), (8, 7), (8, 4)], "left and back at one tick");
    push(&mut bank, 0, 8, 9);
    assert_eq!(changes(&bank, 0), [(5, 4), (8, 9)], "it went on in the same tick");
    check_counts(&bank);
}

#[test]
fn an_instant_settles_over_the_end_of_a_run() {
    let mut bank = wires(1);
    push(&mut bank, 0, 0, 0);
    let ticks: Vec<i64> = (1..=ticks_of(RUN_CHANGES)).collect();
    let values: Vec<u64> = ticks.iter().map(|t| *t as u64 & 1).collect();
    bank.push(0, (&ticks, Planes::of_value(&values)), Instants::Settled).expect("in order");
    let at = ticks_of(RUN_CHANGES);
    // the last of a full run: back to 1, which is what it was before the tick
    push(&mut bank, 0, at, 1);
    let got = changes(&bank, 0);
    assert_eq!(got.get(got.len() - 3..), Some(&[(at - 1, 1), (at, 0), (at, 1)][..]));
    push(&mut bank, 0, at + 1, 0);
    assert_eq!(changes(&bank, 0).last(), Some(&(at + 1, 0)));
    check_counts(&bank);
}

#[test]
fn every_change_of_an_instant_is_kept_when_asked() {
    let mut bank = bank(&[(8, SignalLevels::Two)]);
    let pushed = bank.push(0, (&[0, 0, 5, 5, 5], Planes::of_value(&[1, 2, 3, 3, 2])), Instants::Every);
    assert_eq!(pushed, Ok(3), "the first says the level at the start, one repeats");
    assert_eq!(changes(&bank, 0), [(0, 2), (5, 3), (5, 2)]);
    check_counts(&bank);
}

#[test]
fn a_refused_call_takes_nothing() {
    let mut bank = bank(&[(1, SignalLevels::Two), (3, SignalLevels::Two)]);
    push(&mut bank, 0, 0, 0);
    push(&mut bank, 0, 10, 1);
    bank.advance(8);
    let one = |v: &'static [u64]| Planes::of_value(v);
    let push_error = |e| Err(BankRefused::Push(e));
    let refused = [
        (
            bank.push(0, (&[9], one(&[0])), Instants::Settled),
            push_error(LevelsPushError::Order { at: 9, after: 10 }),
        ),
        (
            bank.push(1, (&[7], one(&[0])), Instants::Settled),
            push_error(LevelsPushError::Order { at: 7, after: 8 }),
        ),
        (bank.push(1, (&[20, 19], one(&[1, 2])), Instants::Settled), push_error(LevelsPushError::Falling)),
        (bank.push(2, (&[20], one(&[1])), Instants::Settled), push_error(LevelsPushError::Signal(2))),
    ];
    for (got, want) in refused {
        assert_eq!(got, want);
    }
    assert!(bank.push(0, (&[20, 21], one(&[0, 2])), Instants::Settled).is_err(), "a level on a wire it has not");
    let other = Planes { value: &[1], other: Some(&[1]), strength: None };
    assert!(bank.push(1, (&[20], other), Instants::Settled).is_err(), "X where the bank has two levels");
    assert_eq!(changes(&bank, 0), [(10, 1)]);
    assert_eq!(changes(&bank, 1), []);
    check_counts(&bank);
}

#[test]
fn a_full_bank_says_so_and_goes_on_once_a_chunk_took_its_changes() {
    const BATCH: usize = 1 << 19;
    let mut bank = wires(2);
    push(&mut bank, 0, 0, 0);
    let batch = |n: i64| -> (Vec<i64>, Vec<u64>) {
        let ticks = (0..ticks_of(BATCH)).map(|i| 1 + n * ticks_of(BATCH) + i);
        ticks.map(|t| (t, t as u64 & 1)).unzip()
    };
    let mut taken = 0;
    let (ticks, values, refused) = loop {
        let (ticks, values) = batch(taken);
        match bank.push(0, (&ticks, Planes::of_value(&values)), Instants::Settled) {
            Ok(n) => assert_eq!(n, BATCH, "every one a change"),
            Err(why) => break (ticks, values, why),
        }
        taken += 1;
    };
    let held = taken as usize * BATCH;
    assert_eq!(refused, BankRefused::OpenFull { changes: held });
    assert!(refused.to_string().contains("`advance`"), "{refused}");
    assert_eq!(bank.changes(), held, "nothing of the call was taken");
    assert_eq!(changes(&bank, 0).len(), held);
    check_counts(&bank);
    let to = ticks.first().copied().expect("a batch");
    bank.advance(to);
    bank.drop_before(to);
    assert!(bank.is_empty(), "a chunk has them all");
    assert_eq!(
        bank.push(0, (&ticks, Planes::of_value(&values)), Instants::Settled),
        Ok(BATCH),
        "the same call again"
    );
    check_counts(&bank);

    let long = LEVELS_CHANGES_MAX as usize + 1;
    let (ticks, values) = (vec![i64::MAX; long], vec![0; long]);
    let refused = bank.push(1, (&ticks, Planes::of_value(&values)), Instants::Settled);
    assert_eq!(refused, Err(BankRefused::BatchTooLong { changes: long }));
    assert_eq!(bank.changes(), BATCH);
}

#[test]
fn what_a_chunk_took_goes_and_the_rest_stays() {
    let mut bank = bank(&[
        (4, SignalLevels::Four),
        (1, SignalLevels::Two),
        (1, SignalLevels::Two),
        (1, SignalLevels::Two),
    ]);
    push(&mut bank, 0, 0, 1);
    let x = Planes { value: &[0], other: Some(&[0b11]), strength: None };
    bank.push(0, (&[4], x), Instants::Settled).expect("in order");
    push(&mut bank, 0, 12, 3);
    push(&mut bank, 1, 0, 0);
    push(&mut bank, 1, 5, 1);
    push(&mut bank, 2, 0, 0);
    bank.gap(2, 6, GapCause::LOST).expect("in order");
    push(&mut bank, 3, 10, 1);
    bank.gap(3, 14, GapCause::LOST).expect("in order");
    check_counts(&bank);
    let before = bank.clone();
    bank.advance(10);
    bank.drop_before(10);
    check_counts(&bank);
    assert_eq!(bank.start(), 10);
    assert_eq!(bank.level(0).and_then(|l| l.other.map(<[u64]>::to_vec)), Some(vec![0b11]), "X from tick 4 on");
    assert_eq!(bank.level(1).map(|l| l.value.to_vec()), Some(vec![1]));
    assert!(bank.level(2).is_none(), "lost at tick 6");
    assert!(bank.level(3).is_none(), "said at tick 10 only");
    assert_eq!(changes(&bank, 0), [(12, 3)]);
    assert_eq!(changes(&bank, 1), []);
    assert!(bank.run(1, 0).is_none(), "a signal that is still again has no list");
    assert_eq!(changes(&bank, 3), [(10, 1)]);
    assert_eq!(
        (0..).map_while(|i| bank.run(3, i)).filter_map(BankRun::gap).collect::<Vec<_>>(),
        [(14, GapCause::LOST)]
    );
    assert_eq!(changes(&before, 1), [(5, 1)], "a reader that took it before keeps it");
}

#[test]
fn a_reader_costs_the_writer_no_more_than_the_run_it_goes_on_in() {
    let mut bank = wires(1);
    push(&mut bank, 0, 0, 0);
    let ticks: Vec<i64> = (1..=10 * ticks_of(RUN_CHANGES) + 5).collect();
    let values: Vec<u64> = ticks.iter().map(|t| *t as u64 & 1).collect();
    bank.push(0, (&ticks, Planes::of_value(&values)), Instants::Settled).expect("in order");
    let reader = bank.clone();
    push(&mut bank, 0, 20 * ticks_of(RUN_CHANGES), 0);
    let (a, b) = (reader.open.first().expect("it changed"), bank.open.first().expect("it changed"));
    assert_eq!(a.frozen.len(), 10);
    assert!(a.frozen.iter().zip(&b.frozen).all(|(a, b)| Arc::ptr_eq(a, b)), "the frozen runs are the same");
}
