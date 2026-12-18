//! A memory store that drops its oldest pieces, then saved by a spill: random pushes, seals, spills and reads.

use eventfull_store_ops::{DroppingOp, check_dropping, decode_dropping, encode_dropping};
use proptest::prelude::*;

/// One random operation: pushes most often, large enough that the bound drops.
fn op() -> impl Strategy<Value = DroppingOp> {
    let push = (any::<u8>(), 24u8..64, prop_oneof![1 => any::<u8>(), 3 => 128u8..=255]).prop_map(|(track, count, size)| DroppingOp::Push {
        track,
        count,
        size,
    });
    prop_oneof![
        20 => push,
        3 => Just(DroppingOp::Seal),
        1 => Just(DroppingOp::Spill),
        2 => Just(DroppingOp::Read),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    /// Whatever the pushes and spills: reads give the newest items as pushed after an evicted hole, nothing drops
    /// after the spill, and the folder reopens as the store read last.
    #[test]
    fn a_dropping_store_spills_and_saves_its_evicted_holes(ops in prop::collection::vec(op(), 1..48)) {
        let checked = check_dropping(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// Pushes past the bound on both tracks, a spill, pushes past the bound again, a move and reads: what was dropped
/// before the spill stays dropped and nothing more drops.
#[test]
fn a_store_dropped_then_spilled_drops_nothing_more() {
    let push = |track| DroppingOp::Push { track, count: 63, size: 255 };
    let mut ops: Vec<_> = (0..24).map(|i| push(i % 2)).collect();
    ops.extend([DroppingOp::Seal, DroppingOp::Read, DroppingOp::Spill]);
    ops.extend((0..24).map(|i| push(i % 2)));
    ops.extend([DroppingOp::Read, DroppingOp::Spill, push(0), DroppingOp::Read]);
    let seen = check_dropping(&ops).expect("the store holds as the check says");
    assert!(seen.dropped > 0, "the bound dropped before the spill: {seen:?}");
    assert_eq!(seen.spills, 2, "{seen:?}");
    assert!(seen.pushed_after > 0, "{seen:?}");
}

#[test]
fn encoded_dropping_operations_decode_to_themselves() {
    let ops = vec![
        DroppingOp::Push { track: 1, count: 63, size: 255 },
        DroppingOp::Seal,
        DroppingOp::Spill,
        DroppingOp::Read,
    ];
    assert_eq!(decode_dropping(&encode_dropping(&ops)), ops);
}
