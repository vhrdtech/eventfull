//! A keep rule at work (CORE-277): random pushes, late items, rules, kept stretches, undo, reopens, copies and a move.

use eventfull_core::{OnHungJudge, OnKeptFull};
use eventfull_store_ops::{JUDGES, KeptMax, WINDOW_PUSH_MAX, WaitMax, WindowOp, check_windows};
use proptest::prelude::*;

fn kept_max() -> impl Strategy<Value = KeptMax> {
    let full = prop_oneof![Just(OnKeptFull::KeepFirst), Just(OnKeptFull::KeepNewest)];
    (0u8..6, full).prop_map(|(mib, full)| KeptMax { mib, full })
}

fn wait_max() -> impl Strategy<Value = WaitMax> {
    let hung = prop_oneof![3 => Just(OnHungJudge::DropAndTell), 1 => Just(OnHungJudge::StopRecording)];
    (0u8..4, hung).prop_map(|(mib, hung)| WaitMax { mib, hung })
}

fn op() -> impl Strategy<Value = WindowOp> {
    prop_oneof![
        20 => (64u8..WINDOW_PUSH_MAX).prop_map(|count| WindowOp::Push { count }),
        8 => (32u8..WINDOW_PUSH_MAX, any::<u8>()).prop_map(|(count, back)| WindowOp::Late { count, back }),
        3 => (0u8..4, kept_max(), wait_max()).prop_map(|(mib, kept, wait)| WindowOp::Rule { mib, kept, wait }),
        2 => (0..JUDGES).prop_map(|who| WindowOp::Judge { who }),
        6 => (0..JUDGES, 0u8..64).prop_map(|(who, back)| WindowOp::Pass { who, back }),
        1 => (0..JUDGES).prop_map(|who| WindowOp::Lose { who }),
        1 => (0..JUDGES).prop_map(|who| WindowOp::Finish { who }),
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
    fn a_window_keeps_and_drops_as_its_rule_says(
        first in 0u8..4,
        kept in kept_max(),
        wait in wait_max(),
        ops in prop::collection::vec(op(), 1..60),
    ) {
        let ops: Vec<WindowOp> = std::iter::once(WindowOp::Rule { mib: first, kept, wait }).chain(ops).collect();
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
    let mut ops = vec![WindowOp::Rule { mib: 1, kept: KeptMax::ALL, wait: WaitMax::NONE }];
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
    assert!(seen[0].moved);
    for seen in seen {
        assert!(seen.dropped > 1500 && seen.late_dropped > 1000, "{seen:?}");
        assert!(seen.holes >= 3 && seen.kept_dropped == 0, "{seen:?}");
    }
}

/// Stretches past what they may hold: some go for it, by either setting.
#[test]
fn the_check_reaches_the_limit_of_what_is_kept() {
    for full in [OnKeptFull::KeepFirst, OnKeptFull::KeepNewest] {
        let mut ops = vec![WindowOp::Rule { mib: 1, kept: KeptMax { mib: 2, full }, wait: WaitMax::NONE }];
        for _ in 0..12 {
            ops.push(WindowOp::Keep { back: 0, count: 31 });
            ops.extend([WindowOp::Push { count: WINDOW_PUSH_MAX - 1 }].repeat(6));
            ops.push(WindowOp::Read);
        }
        let seen = check_windows(&ops).unwrap_or_else(|m| panic!("{full:?}: {m:?}"));
        for seen in seen {
            assert!(seen.kept_dropped > 500 && seen.holes > 1, "{full:?}: {seen:?}");
        }
    }
}

/// Judges that pass, hang and come back: items go once passed, some unjudged, and the run stops where the rule says so.
#[test]
fn the_check_reaches_judges_that_hang() {
    for hung in [OnHungJudge::DropAndTell, OnHungJudge::StopRecording] {
        let push = WindowOp::Push { count: WINDOW_PUSH_MAX - 1 };
        let wait = WaitMax { mib: 2, hung };
        let mut ops = vec![
            WindowOp::Rule { mib: 1, kept: KeptMax::ALL, wait },
            WindowOp::Judge { who: 0 },
            WindowOp::Judge { who: 1 },
        ];
        for _ in 0..16 {
            ops.extend([push, WindowOp::Pass { who: 0, back: 0 }, WindowOp::Pass { who: 1, back: 40 }]);
        }
        ops.push(WindowOp::Lose { who: 1 });
        ops.extend([push, WindowOp::Pass { who: 0, back: 0 }].repeat(16));
        ops.extend([
            WindowOp::Read,
            WindowOp::Judge { who: 1 },
            WindowOp::Finish { who: 1 },
            WindowOp::Reopen,
        ]);
        ops.extend([push, WindowOp::Pass { who: 0, back: 0 }].repeat(16));
        let seen = check_windows(&ops).unwrap_or_else(|m| panic!("{hung:?}: {m:?}"));
        let stops = hung == OnHungJudge::StopRecording;
        for seen in seen {
            assert!(
                seen.dropped > 2000 && (seen.unjudged > 500) != stops && seen.stopped == u64::from(stops),
                "{hung:?}: {seen:?}"
            );
        }
    }
}
