//! A keep rule at work (CORE-277): random pushes, late items, rules, kept stretches, undo, reopens, copies and a move.

use eventfull_core::OnKeptFull;
use eventfull_store_ops::{KeptMax, WINDOW_PUSH_MAX, WindowOp, check_windows};
use proptest::prelude::*;

fn kept_max() -> impl Strategy<Value = KeptMax> {
    let full = prop_oneof![Just(OnKeptFull::KeepFirst), Just(OnKeptFull::KeepNewest)];
    (0u8..6, full).prop_map(|(mib, full)| KeptMax { mib, full })
}

fn op() -> impl Strategy<Value = WindowOp> {
    prop_oneof![
        20 => (64u8..WINDOW_PUSH_MAX).prop_map(|count| WindowOp::Push { count }),
        8 => (32u8..WINDOW_PUSH_MAX, any::<u8>()).prop_map(|(count, back)| WindowOp::Late { count, back }),
        3 => (0u8..4, kept_max()).prop_map(|(mib, kept)| WindowOp::Rule { mib, kept }),
        3 => (any::<u8>(), any::<u8>()).prop_map(|(back, count)| WindowOp::Keep { back, count }),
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
    fn a_window_keeps_and_drops_as_its_rule_says(first in 0u8..4, kept in kept_max(), ops in prop::collection::vec(op(), 1..60)) {
        let ops: Vec<WindowOp> = std::iter::once(WindowOp::Rule { mib: first, kept }).chain(ops).collect();
        let checked = check_windows(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// A sequence that reaches what the check looks at: items and late ones go, before, after and between stretches kept, before and
/// after a reopen, and the store moves.
#[test]
fn the_check_reaches_what_it_checks() {
    let push = WindowOp::Push { count: WINDOW_PUSH_MAX - 1 };
    let late = WindowOp::Late { count: WINDOW_PUSH_MAX - 1, back: 40 };
    let mut ops = vec![WindowOp::Rule { mib: 1, kept: KeptMax::ALL }];
    ops.extend([push, late].repeat(12));
    ops.extend([WindowOp::Reopen, WindowOp::Bytes, WindowOp::Keep { back: 5, count: 4 }]);
    ops.extend([push, late].repeat(12));
    ops.extend([WindowOp::Bytes, WindowOp::Keep { back: 5, count: 4 }]);
    ops.extend([push, late].repeat(12));
    ops.push(WindowOp::LetGo);
    ops.extend([push, late].repeat(8));
    ops.push(WindowOp::Spill);
    ops.extend([push, late].repeat(2));
    let seen = check_windows(&ops).unwrap_or_else(|m| panic!("{m:?}"));
    assert!(seen.dropped > 1500 && seen.late_dropped > 1000 && seen.moved, "{seen:?}");
    assert!(seen.holes >= 3 && seen.kept_dropped == 0, "{seen:?}");
}

/// Stretches past what they may hold: some go for it, by either setting.
#[test]
fn the_check_reaches_the_limit_of_what_is_kept() {
    for full in [OnKeptFull::KeepFirst, OnKeptFull::KeepNewest] {
        let mut ops = vec![WindowOp::Rule { mib: 1, kept: KeptMax { mib: 2, full } }];
        for _ in 0..12 {
            ops.push(WindowOp::Keep { back: 0, count: 31 });
            ops.extend([WindowOp::Push { count: WINDOW_PUSH_MAX - 1 }].repeat(6));
            ops.push(WindowOp::Read);
        }
        let seen = check_windows(&ops).unwrap_or_else(|m| panic!("{full:?}: {m:?}"));
        assert!(seen.kept_dropped > 500 && seen.holes > 1, "{full:?}: {seen:?}");
    }
}
