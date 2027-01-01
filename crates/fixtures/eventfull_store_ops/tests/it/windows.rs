//! A keep rule at work (CORE-277): random pushes, late items, rules, kept stretches, undo, reopens, copies and a move.

use eventfull_store_ops::{WINDOW_PUSH_MAX, WindowOp, check_windows};
use proptest::prelude::*;

fn op() -> impl Strategy<Value = WindowOp> {
    prop_oneof![
        20 => (64u8..WINDOW_PUSH_MAX).prop_map(|count| WindowOp::Push { count }),
        8 => (32u8..WINDOW_PUSH_MAX, any::<u8>()).prop_map(|(count, back)| WindowOp::Late { count, back }),
        3 => (0u8..4).prop_map(|mib| WindowOp::Rule { mib }),
        2 => (any::<u8>(), any::<u8>()).prop_map(|(back, count)| WindowOp::Keep { back, count }),
        2 => Just(WindowOp::LetGo),
        2 => Just(WindowOp::Undo),
        1 => Just(WindowOp::Redo),
        1 => Just(WindowOp::Reopen),
        1 => Just(WindowOp::Bytes),
        1 => Just(WindowOp::Spill),
        2 => Just(WindowOp::Read),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// Whatever the operations, each item is read as pushed or named as gone, and only what a rule lets go of goes.
    #[test]
    fn a_window_keeps_and_drops_as_its_rule_says(first in 0u8..4, ops in prop::collection::vec(op(), 1..60)) {
        let ops: Vec<WindowOp> = std::iter::once(WindowOp::Rule { mib: first }).chain(ops).collect();
        let checked = check_windows(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// A sequence that reaches what the check looks at: items and late ones go, before and after a reopen, and the store moves.
#[test]
fn the_check_reaches_what_it_checks() {
    let push = WindowOp::Push { count: WINDOW_PUSH_MAX - 1 };
    let late = WindowOp::Late { count: WINDOW_PUSH_MAX - 1, back: 40 };
    let mut ops = vec![WindowOp::Rule { mib: 1 }];
    ops.extend([push, late].repeat(12));
    ops.extend([WindowOp::Reopen, WindowOp::Bytes, WindowOp::Keep { back: 5, count: 4 }]);
    ops.extend([push, late].repeat(8));
    ops.push(WindowOp::LetGo);
    ops.extend([push, late].repeat(8));
    ops.push(WindowOp::Spill);
    ops.extend([push, late].repeat(2));
    let seen = check_windows(&ops).unwrap_or_else(|m| panic!("{m:?}"));
    assert!(seen.dropped > 1500 && seen.late_dropped > 1000 && seen.moved, "{seen:?}");
}
