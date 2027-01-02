//! A bank of digital signals: random levels, gaps, pauses, chunks, kills, closes, compacts and spills.

use eventfull_store_ops::{BankOp, check_banks, check_banks_seen};
use proptest::prelude::*;

/// One random operation: levels most often, many of them at one tick with another.
fn op() -> impl Strategy<Value = BankOp> {
    let step = || prop_oneof![2 => Just(0u8), 3 => 1u8..5, 1 => any::<u8>()];
    prop_oneof![
        24 => (0u8..3, step(), 0u8..3).prop_map(|(signal, step, value)| BankOp::Push { signal, step, value }),
        2 => (0u8..3, step()).prop_map(|(signal, step)| BankOp::Gap { signal, step }),
        8 => (0u8..12).prop_map(|by| BankOp::Advance { by }),
        3 => Just(BankOp::Seal),
        2 => (0u8..4).prop_map(|skip| BankOp::Restart { skip }),
        1 => Just(BankOp::Cut),
        1 => (0u8..4, any::<bool>()).prop_map(|(skip, compact)| BankOp::Reopen { skip, compact }),
        1 => Just(BankOp::Spill),
        2 => any::<u8>().prop_map(|chunks| BankOp::Quiet { chunks }),
        2 => (any::<u8>(), 0u8..32).prop_map(|(back, len)| BankOp::Keep { back, len }),
        3 => Just(BankOp::Read),
        1 => Just(BankOp::Kill),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    /// Whatever is done to a bank, everything said of it reads once, and a kill loses only what no chunk holds.
    #[test]
    fn a_bank_reads_as_it_was_written(ops in prop::collection::vec(op(), 1..80)) {
        let checked = check_banks(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// Each operation once, with changes before and after it.
#[test]
fn every_operation_leaves_a_bank_whole() {
    let level = |signal, value| BankOp::Push { signal, step: 1, value };
    let around = |op: BankOp| {
        [
            level(0, 1),
            level(1, 7),
            BankOp::Advance { by: 4 },
            op,
            level(0, 0),
            level(1, 200),
            BankOp::Read,
        ]
    };
    let ops: Vec<BankOp> = [
        BankOp::Gap { signal: 0, step: 2 },
        BankOp::Seal,
        BankOp::Restart { skip: 0 },
        BankOp::Restart { skip: 9 },
        BankOp::Cut,
        BankOp::Keep { back: 2, len: 9 },
        BankOp::Quiet { chunks: 63 },
        BankOp::Reopen { skip: 0, compact: false },
        BankOp::Spill,
        BankOp::Reopen { skip: 3, compact: true },
        BankOp::Kill,
    ]
    .into_iter()
    .flat_map(around)
    .collect();
    let seen = check_banks_seen(&ops).expect("as the model");
    assert!(seen.gone_to > 100 && seen.holes > 1, "the rule let go on both sides of what is kept: {seen:?}");
}

/// Levels that did not change have no number: what a stop takes of them from memory is told by its ticks, apart from every hole told
/// before, also of one that began before the track went to memory (CORE-277).
#[test]
fn a_stop_takes_a_quiet_bank_from_memory() {
    let level = |signal, step| BankOp::Push { signal, step, value: 0 };
    let cases = [
        vec![level(0, 0), BankOp::Restart { skip: 1 }],
        vec![BankOp::Quiet { chunks: 9 }],
        vec![
            level(1, 0),
            BankOp::Keep { back: 45, len: 13 },
            BankOp::Quiet { chunks: 40 },
            BankOp::Kill,
        ],
        vec![level(0, 1), BankOp::Reopen { skip: 0, compact: false }, BankOp::Quiet { chunks: 8 }],
        vec![
            level(0, 1),
            BankOp::Quiet { chunks: 9 },
            BankOp::Reopen { skip: 0, compact: false },
            BankOp::Quiet { chunks: 8 },
        ],
    ];
    for ops in cases {
        check_banks(&ops).unwrap_or_else(|e| panic!("{ops:?}: {e:?}"));
    }
}
