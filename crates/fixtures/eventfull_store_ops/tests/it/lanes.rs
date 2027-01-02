//! The items of lanes with their stamps (CORE-288): random histories, asked after every step.

use eventfull_store_ops::{LaneOp, check_lanes};
use proptest::prelude::*;

fn op() -> impl Strategy<Value = LaneOp> {
    let run = any::<u8>;
    let track = any::<u8>;
    let part = || prop::option::of((0u16..400, any::<u8>()));
    prop_oneof![
        3 => Just(LaneOp::Begin),
        16 => (run(), track(), 0u16..400, 0u8..30, 1u8..8)
            .prop_map(|(run, track, start, len, count)| LaneOp::Push { run, track, start, len, count }),
        2 => (run(), track(), 0u16..500, 0u8..90).prop_map(|(run, track, start, len)| LaneOp::Gap { run, track, start, len }),
        2 => run().prop_map(|run| LaneOp::Seal { run }),
        3 => run().prop_map(|run| LaneOp::Close { run }),
        1 => run().prop_map(|run| LaneOp::Reopen { run }),
        8 => (run(), part()).prop_map(|(run, part)| LaneOp::Put { run, part }),
        2 => (0u8..4).prop_map(|back| LaneOp::Withdraw { back }),
        2 => run().prop_map(|run| LaneOp::Delete { run }),
        1 => run().prop_map(|run| LaneOp::Restore { run }),
        3 => Just(LaneOp::Undo),
        2 => Just(LaneOp::Redo),
        1 => (run(), track()).prop_map(|(run, track)| LaneOp::Prune { run, track }),
        1 => Just(LaneOp::Cut),
        1 => Just(LaneOp::Compact),
    ]
}

/// Two runs put, one over a part of the other, before the operations.
fn ops() -> impl Strategy<Value = Vec<LaneOp>> {
    let start = [
        LaneOp::Begin,
        LaneOp::Put { run: 0, part: None },
        LaneOp::Begin,
        LaneOp::Put { run: 1, part: Some((90, 200)) },
    ];
    prop::collection::vec(op(), 1..40).prop_map(move |ops| start.into_iter().chain(ops).collect())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// Whatever the history, a lane's answer is the timeline's read, and no stamp ever stands for two sets of items.
    #[test]
    fn lanes_are_answered_as_the_timeline_reads(ops in ops()) {
        let checked = check_lanes(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// Every operation once, so that none is silently refused each time.
#[test]
fn every_lane_operation_once() {
    let push = |run, track, start| LaneOp::Push { run, track, start, len: 12, count: 7 };
    let seen = check_lanes(&[
        LaneOp::Begin,
        LaneOp::Put { run: 0, part: None },
        push(0, 0, 30),
        push(0, 1, 30),
        push(0, 0, 5),
        LaneOp::Gap { run: 0, track: 0, start: 80, len: 60 },
        push(0, 0, 240),
        LaneOp::Seal { run: 0 },
        LaneOp::Begin,
        push(1, 0, 90),
        push(1, 1, 90),
        LaneOp::Put { run: 1, part: Some((35, 70)) },
        LaneOp::Undo,
        LaneOp::Redo,
        LaneOp::Close { run: 0 },
        LaneOp::Cut,
        LaneOp::Reopen { run: 0 },
        push(0, 0, 400),
        LaneOp::Close { run: 0 },
        LaneOp::Close { run: 1 },
        LaneOp::Withdraw { back: 0 },
        LaneOp::Put { run: 1, part: None },
        LaneOp::Delete { run: 1 },
        LaneOp::Restore { run: 1 },
        LaneOp::Compact,
    ])
    .expect("as the timeline reads");
    assert!(seen.same > 0 && seen.moved > 0 && seen.with_holes > 0 && seen.merged > 0, "{seen:?}");
}
