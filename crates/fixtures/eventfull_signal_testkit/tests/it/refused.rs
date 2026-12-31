//! What is refused, and that each refusal says why.

use std::sync::Arc;

use eventfull_signal::{
    Alphabet, GapCause, JoinError, Levels, MemoryError, MemorySignal, PickError, SIGNAL_WIDTH_MAX, SignalInfo, SignalRead, Strength,
    joined, joined_mapped, pick,
};
use eventfull_time::{ClockKey, ClockMap, Tick, Ticks};
use exact_units::{Count, Index};

fn info(width: u32, alphabet: Alphabet) -> SignalInfo {
    SignalInfo {
        width: Count::new(width),
        alphabet,
        clock: ClockKey(1),
        early: Ticks(0),
    }
}

fn signal(width: u32) -> Arc<dyn SignalRead> {
    Arc::new(MemorySignal::new(info(width, Alphabet::Two)).expect("a width"))
}

#[test]
fn a_memory_signal_takes_only_what_fits() {
    assert_eq!(MemorySignal::new(info(0, Alphabet::Two)).map(|_| ()), Err(MemoryError::Width));
    assert_eq!(MemorySignal::new(info(65_536, Alphabet::Two)).map(|_| ()), Err(MemoryError::Width));

    let mut two = MemorySignal::new(info(2, Alphabet::Two)).expect("a width");
    let bits = |b: &'static [u64]| Levels::of_bits(b);
    assert_eq!(two.change(Tick(0), bits(&[1])), Err(MemoryError::Order), "a change before a start");
    assert_eq!(two.start(Tick(0), bits(&[4])), Err(MemoryError::Levels), "a bit past the width");
    assert_eq!(two.start(Tick(0), bits(&[1, 0])), Err(MemoryError::Levels), "a word too many");
    let z = Levels { value: &[0], other: Some(&[1]), strength: None };
    assert_eq!(two.start(Tick(0), z), Err(MemoryError::Levels), "Z in a signal of two levels");
    two.start(Tick(5), bits(&[1])).expect("a start");
    assert_eq!(two.start(Tick(6), bits(&[1])), Err(MemoryError::Order), "a start without a gap");
    let backward = two.change(Tick(4), bits(&[0]));
    assert_eq!(backward, Err(MemoryError::Backward { at: Tick(4), known_to: Tick(5) }));
    two.lose(Tick(8), GapCause::Lost).expect("a gap");
    assert_eq!(two.change(Tick(9), bits(&[0])), Err(MemoryError::Order), "a change in a gap");
    two.end(Tick(10)).expect("an end");
    assert_eq!(two.hold_to(Tick(11)), Err(MemoryError::Ended));
}

#[test]
fn the_seven_codes_no_level_has_are_refused() {
    let mut nine = MemorySignal::new(info(1, Alphabet::Nine)).expect("a width");
    let mut taken = Vec::new();
    for code in 0..16_u64 {
        let plane = |bit: u32| [code >> bit & 1];
        let (value, other, weak, special) = (plane(0), plane(1), plane(2), plane(3));
        let strength = Some(Strength { weak: &weak, special: &special });
        let levels = Levels { value: &value, other: Some(&other), strength };
        let mut copy = nine.clone();
        if copy.start(Tick(0), levels).is_ok() {
            taken.push(code);
        }
        assert_eq!(levels.level(Index::new(0)).is_some(), taken.last() == Some(&code), "code {code}");
    }
    assert_eq!(taken, [0b0000, 0b0001, 0b0010, 0b0011, 0b0100, 0b0101, 0b0111, 0b1011, 0b1111]);
    nine.end(Tick(0)).expect("an end");
}

#[test]
fn wires_a_signal_has_not_are_refused() {
    assert_eq!(pick(signal(3), &[]).map(|_| ()), Err(PickError::Nothing));
    let wire = Index::new(3);
    assert_eq!(pick(signal(3), &[wire]).map(|_| ()), Err(PickError::NoSuchWire { wire, width: Count::new(3) }));
    let many = vec![Index::new(0); 65_536];
    assert_eq!(pick(signal(3), &many).map(|_| ()), Err(PickError::TooWide { wires: Count::new(65_536) }));
}

#[test]
fn signals_that_do_not_join_are_refused() {
    assert_eq!(joined(&[]).map(|_| ()), Err(JoinError::Nothing));
    let widest = signal(SIGNAL_WIDTH_MAX.get());
    let refused = joined(&[widest, signal(1)]).map(|_| ());
    assert_eq!(refused, Err(JoinError::TooWide { wires: Count::new(65_536) }));

    let map = |from, to| ClockMap::offset(ClockKey(from), ClockKey(to), Tick(0), Tick(0));
    let other = joined_mapped(&[(signal(1), map(2, 9))], ClockKey(9)).map(|_| ());
    assert_eq!(other, Err(JoinError::Clocks { expected: ClockKey(2), got: ClockKey(1), part: Index::new(0) }));
    let onto = joined_mapped(&[(signal(1), map(1, 8))], ClockKey(9)).map(|_| ());
    assert_eq!(onto, Err(JoinError::MapOnto { expected: ClockKey(9), got: ClockKey(8) }));
    let one_way = joined_mapped(&[(signal(1), map(1, 9).into_one_way())], ClockKey(9)).map(|_| ());
    assert_eq!(one_way, Err(JoinError::OneWay { from: ClockKey(1) }));
}
