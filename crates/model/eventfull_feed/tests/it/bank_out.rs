//! What an author puts into a bank, and how it is taken (FEED-11).

use eventfull_feed::{BankMisuse, BankOut, BankPiece, LevelsBatch, TrackForm, TrackShape};
use eventfull_feed_api::GapCause;
use eventfull_signal::{GapCause as Unknown, Levels};
use eventfull_time::Tick;

use crate::bank::{BANK, definition_of_bank};
use crate::made::{record, track};

fn bank() -> BankOut {
    let form = TrackForm::read(&record(&definition_of_bank())).expect("a track that a feed carries");
    let TrackShape::Levels(shape) = form.shape else {
        panic!("the definition is of a bank");
    };
    BankOut::new(track(BANK), shape)
}

const ONE: Levels<'static> = Levels { value: &[1], other: None, strength: None };
const ZERO: Levels<'static> = Levels { value: &[0], other: None, strength: None };

/// From where to where it goes, and the signal and tick of each change.
fn told(batch: &LevelsBatch) -> (i64, i64, Vec<(u32, i64)>) {
    let changes = batch.runs.iter().flat_map(|run| run.changes.ticks().iter().map(|tick| (run.signal, *tick)));
    (batch.from.0, batch.to.0, changes.collect())
}

#[test]
fn what_is_put_is_taken_up_to_where_it_is_complete() {
    let mut bank = bank();
    assert_eq!((bank.known_to(), bank.size()), (None, 0));
    assert_eq!(bank.change(0, Tick(5), ONE), Ok(true));
    let one = bank.size();
    assert!(one > 0);
    assert_eq!(bank.change(0, Tick(6), ONE), Ok(false), "the level that it has");
    assert_eq!(bank.size(), one, "what says nothing new takes nothing");
    assert_eq!(bank.change(0, Tick(9), ZERO), Ok(true));
    assert_eq!(bank.change(3, Tick(7), ONE), Ok(true), "another signal may come later");
    let batch = bank.take(Tick(9)).expect("two changes");
    assert_eq!(told(&batch), (5, 9, vec![(0, 5), (3, 7)]));
    assert_eq!((bank.known_to(), bank.size()), (Some(Tick(9)), one), "the change at 9 waits");
    assert_eq!(told(&bank.take_all(None).expect("the change at 9")), (9, 10, vec![(0, 9)]));
    assert_eq!((bank.known_to(), bank.size()), (Some(Tick(10)), 0));
    assert!(bank.take(Tick(20)).is_none(), "nothing but the time");
    assert_eq!(bank.known_to(), Some(Tick(20)));
}

#[test]
fn losses_take_room_until_they_are_taken() {
    let mut bank = bank();
    bank.change(0, Tick(1), ONE).expect("a level of it");
    let before = bank.size();
    for at in 1..50 {
        assert_eq!(bank.lose(0, Tick(2 * at), Unknown::Lost), Ok(true));
        assert_eq!(bank.change(0, Tick(2 * at + 1), ONE), Ok(true));
    }
    let all = bank.size();
    assert!(all > 50 * before, "{all}");
    drop(bank.take(Tick(50)).expect("half of them"));
    assert!((all / 3..all * 2 / 3).contains(&bank.size()), "{} of {all}", bank.size());
}

#[test]
fn a_bank_that_stops_is_unknown_until_it_is_told_again() {
    let mut bank = bank();
    bank.change(0, Tick(5), ONE).expect("a level of it");
    let [levels, gap] = bank.stop(Some(Tick(8)), GapCause::Damaged);
    let Some(BankPiece::Levels(batch)) = levels else {
        panic!("{levels:?}")
    };
    assert_eq!(told(&batch), (5, 8, vec![(0, 5)]));
    assert!(matches!(gap, Some(BankPiece::Gap(GapCause::Damaged))), "{gap:?}");
    assert_eq!(bank.known_to(), None);
    assert!(matches!(bank.stop(Some(Tick(9)), GapCause::Damaged), [None, None]), "nothing was known");
    assert_eq!(bank.change(0, Tick(12), ONE), Ok(true), "the level is told again");
    assert_eq!(told(&bank.take_all(None).expect("it")), (12, 13, vec![(0, 12)]));
}

#[test]
fn what_no_bank_holds_is_refused() {
    let mut bank = bank();
    assert_eq!(bank.change(4, Tick(0), ONE), Err(BankMisuse::NoSignal(4)));
    assert_eq!(bank.lose(u32::MAX, Tick(0), Unknown::Lost), Err(BankMisuse::NoSignal(u32::MAX)));
    let wide = Levels { value: &[2], ..ONE };
    assert_eq!(bank.change(0, Tick(0), wide), Err(BankMisuse::Levels(0)), "a second wire");
    let long = Levels { value: &[1, 0], ..ONE };
    assert_eq!(bank.change(0, Tick(0), long), Err(BankMisuse::Levels(0)), "a second word");
    let floating = Levels { other: Some(&[1]), ..ONE };
    assert_eq!(bank.change(0, Tick(0), floating), Err(BankMisuse::Levels(0)), "X on a wire of two levels");
    assert_eq!(bank.change(0, Tick(i64::MAX), ONE), Err(BankMisuse::LastTick(0)));
    assert_eq!(bank.lose(0, Tick(i64::MAX), Unknown::Lost), Err(BankMisuse::LastTick(0)));
    assert_eq!((bank.size(), bank.last(None)), (0, None), "nothing of it stays");
    assert!(bank.take_all(None).is_none());
}
