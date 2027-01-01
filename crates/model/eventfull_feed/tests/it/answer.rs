//! Where a source goes on after the answer of an attach.

use eventfull_feed::{AnswerError, go_on};
use eventfull_feed_api::{AttachedOwned, Bad, Input, Limits, Next, Part, Position, RunId};
use exact_units::Fixed;
use ww_tape::ItemNum;

use crate::made::track;

const RUN: RunId = RunId { record: [3; 16], nonce: 9 };

/// Tracks 1 and 2 of a run, the second from item 10 on.
fn inputs() -> [Input; 2] {
    [(1, 0), (2, 10)].map(|(n, first)| Input {
        track: track(n),
        run: RUN,
        first_item: ItemNum::new(first),
        by_module: false,
    })
}

fn at(number: u32, item: u64) -> Position {
    Position {
        track: track(number),
        run: RUN,
        next_item: ItemNum::new(item),
        known_to: None,
    }
}

fn answered(positions: Vec<Position>) -> Result<Vec<Next>, AnswerError> {
    go_on(&inputs(), &AttachedOwned { go_on: positions, limits: Limits::DEFAULT, wanted: vec![] })
}

#[test]
fn a_source_goes_on_where_the_answer_says() {
    let next = |n, item| Next { track: track(n), item: ItemNum::new(item), known_to: None };
    assert_eq!(answered(vec![]), Ok(vec![]), "all from their first item");
    assert_eq!(answered(vec![at(2, 11), at(1, 5)]), Ok(vec![next(2, 11), next(1, 5)]), "each from its own");
    assert_eq!(answered(vec![at(2, 10)]), Ok(vec![]), "its first item is where it starts anyway");
}

#[test]
fn a_position_in_another_run_says_nothing() {
    let other = Position { run: RunId { nonce: 8, ..RUN }, ..at(1, 5) };
    assert_eq!(answered(vec![other]), Ok(vec![]), "the track starts at its first item");
    let before = Position { run: RunId { nonce: 8, ..RUN }, ..at(2, 3) };
    assert_eq!(answered(vec![before]), Ok(vec![]), "where the other run was does not matter");
}

#[test]
fn an_answer_that_does_not_belong_to_its_attach_is_refused() {
    assert_eq!(answered(vec![at(3, 0)]), Err(AnswerError::NotAttached(track(3))), "nobody asked for it");
    let early = AnswerError::TooEarly {
        track: track(2),
        item: ItemNum::new(9),
        first_item: ItemNum::new(10),
    };
    assert_eq!(answered(vec![at(2, 9)]), Err(early), "an item that the module may not see");
    let twice = answered(vec![at(1, 5), at(1, 6)]);
    assert!(matches!(twice, Err(AnswerError::Bad(Bad::Twice(_)))), "two places: {twice:?}");
    let limits = Limits { frame: Fixed::new(100), ..Limits::DEFAULT };
    let small = go_on(&inputs(), &AttachedOwned { go_on: vec![], limits, wanted: vec![] });
    assert!(
        matches!(small, Err(AnswerError::Bad(Bad::TooSmall { part: Part::Frame, .. }))),
        "no frame is that small: {small:?}"
    );
}
