//! Keep rules of a track being written (CORE-277): random rules, stretches kept and dropped, undo and opens.

use eventfull_store_ops::{KEEP_ITEMS, KeepOp, KeepsSeen, check_keeps, decode_keeps, encode_keeps};
use proptest::prelude::*;

fn op() -> impl Strategy<Value = KeepOp> {
    let first = || 0..KEEP_ITEMS;
    prop_oneof![
        4 => (0u8..4).prop_map(|window| KeepOp::Rule { window }),
        6 => (0u8..24).prop_map(|next| KeepOp::From { next }),
        3 => (first(), 0u8..8).prop_map(|(first, count)| KeepOp::Keep { first, count }),
        3 => (any::<u8>(), any::<bool>()).prop_map(|(nth, held)| KeepOp::Hold { nth, held }),
        2 => (0u8..4).prop_map(|count| KeepOp::NotKept { count }),
        16 => (first(), 0u8..8, any::<bool>()).prop_map(|(first, count, unjudged)| KeepOp::Drop { first, count, unjudged }),
        8 => (first(), any::<bool>()).prop_map(|(next, second)| KeepOp::Quiet { next, second }),
        4 => Just(KeepOp::Undo),
        3 => Just(KeepOp::Redo),
        2 => Just(KeepOp::Cut),
        1 => Just(KeepOp::Compact),
        2 => Just(KeepOp::Open),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    /// Whatever the operations, a project holds the rules, stretches and holes the model says, and so does its file.
    #[test]
    fn a_project_keeps_and_drops_as_the_model_does(ops in prop::collection::vec(op(), 1..48)) {
        let checked = check_keeps(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

fn every_keep_operation() -> Vec<KeepOp> {
    let drop = |first, end: u8, unjudged| KeepOp::Drop { first, count: end - first - 1, unjudged };
    vec![
        // refused: no rule yet
        drop(0, 4, false),
        KeepOp::Rule { window: 1 },
        // refused: recorded before the rule
        drop(0, 4, false),
        KeepOp::From { next: 4 },
        drop(4, 8, false),
        KeepOp::Keep { first: 10, count: 3 },
        KeepOp::Open,
        drop(8, 10, false),
        // refused: kept
        drop(10, 12, false),
        KeepOp::Undo,
        KeepOp::Redo,
        KeepOp::Hold { nth: 0, held: false },
        KeepOp::Cut,
        drop(10, 14, true),
        // refused: gone already
        drop(12, 15, false),
        KeepOp::Rule { window: 2 },
        KeepOp::From { next: 20 },
        KeepOp::Open,
        drop(14, 20, false),
        drop(20, 24, false),
        KeepOp::NotKept { count: 3 },
        KeepOp::Undo,
        // the undone rule still holds for what was recorded under it, beside the one before it
        drop(24, 26, false),
        // two ticks without an item before item 30, then the one before item 26, which joins what went
        KeepOp::Quiet { next: 30, second: true },
        KeepOp::Quiet { next: 30, second: false },
        KeepOp::Quiet { next: 26, second: false },
        // refused: gone already
        KeepOp::Quiet { next: 25, second: true },
        KeepOp::Open,
        KeepOp::Rule { window: 0 },
        KeepOp::Compact,
    ]
}

/// A sequence of every operation, across opens. An undo of a rule leaves the one before it over what it covered.
#[test]
fn every_keep_operation_does_what_the_model_says() {
    let seen = check_keeps(&every_keep_operation()).expect("the project holds as the check says");
    assert!(seen.drops >= 6 && seen.refused >= 4, "{seen:?}");
    assert_eq!(
        KeepsSeen { drops: 0, refused: 0, ..seen },
        KeepsSeen { holes: 7, turned: 3, ..KeepsSeen::default() }
    );
}

#[test]
fn encoded_keep_operations_decode_to_themselves() {
    let ops = every_keep_operation();
    assert_eq!(decode_keeps(&encode_keeps(&ops)), ops);
}
