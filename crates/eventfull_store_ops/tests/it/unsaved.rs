//! Unsaved runs' property test and fuzz corpus: random operations on unsaved runs checked against the same runs
//! written saved from the start.

use eventfull_store_ops::{UnsavedOp, check_unsaved, decode_unsaved, encode_unsaved};
use proptest::prelude::*;

/// One random operation: pushes most often, large enough that bounds drop.
fn op() -> impl Strategy<Value = UnsavedOp> {
    let push = (any::<u8>(), any::<u8>(), 24u8..64, prop_oneof![1 => any::<u8>(), 3 => 128u8..=255])
        .prop_map(|(run, track, count, size)| UnsavedOp::Push { run, track, count, size });
    prop_oneof![
        2 => any::<u8>().prop_map(|mib| UnsavedOp::Begin { mib }),
        20 => push,
        3 => any::<u8>().prop_map(|run| UnsavedOp::Seal { run }),
        2 => (any::<u8>(), any::<u8>()).prop_map(|(run, mib)| UnsavedOp::SetMax { run, mib }),
        1 => any::<u8>().prop_map(|mib| UnsavedOp::SetTotal { mib }),
        2 => any::<u8>().prop_map(|run| UnsavedOp::Save { run }),
        1 => any::<u8>().prop_map(|run| UnsavedOp::Discard { run }),
        1 => any::<u8>().prop_map(|run| UnsavedOp::Close { run }),
        2 => Just(UnsavedOp::Read),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    /// Whatever the pushes, bounds, saves and discards: held bytes stay within the bounds plus a piece, what is
    /// dropped is counted exactly, reads give items as pushed or evicted holes, and a save keeps what was held then
    /// and everything after.
    #[test]
    fn unsaved_runs_hold_their_bounds_and_save_whole(ops in prop::collection::vec(op(), 1..48)) {
        let checked = check_unsaved(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// A sequence that touches every operation: two runs over their bounds, a lower bound and total, a save of a run
/// that lost pieces and written on, a discard, closes and reads. `seeds-unsaved/every-operation` is its bytes.
pub(crate) fn every_unsaved_operation() -> Vec<UnsavedOp> {
    let push = |run, track| UnsavedOp::Push { run, track, count: 63, size: 255 };
    let mut ops = vec![UnsavedOp::Begin { mib: 0 }, UnsavedOp::Begin { mib: 1 }];
    for _ in 0..6 {
        ops.extend([push(0, 0), push(0, 1), push(1, 0)]);
    }
    ops.extend([
        UnsavedOp::Seal { run: 0 },
        UnsavedOp::Read,
        UnsavedOp::SetMax { run: 1, mib: 0 },
        UnsavedOp::SetTotal { mib: 1 },
        UnsavedOp::Read,
        UnsavedOp::Save { run: 0 },
        push(0, 0),
        push(0, 1),
        UnsavedOp::Read,
        UnsavedOp::Begin { mib: 3 },
        push(2, 1),
        UnsavedOp::Close { run: 2 },
        UnsavedOp::Discard { run: 1 },
        UnsavedOp::Read,
    ]);
    ops
}

#[test]
fn every_unsaved_operation_once() {
    let seen = check_unsaved(&every_unsaved_operation()).expect("unsaved runs hold as the check says");
    assert!(seen.dropped > 0 && seen.saved_dropped > 0, "bounds dropped before the save: {seen:?}");
    assert_eq!((seen.saved, seen.discarded), (1, 1), "{seen:?}");
}

#[test]
fn every_unsaved_seed_holds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds-unsaved");
    let mut seeds: Vec<_> = std::fs::read_dir(&dir).expect("the seeds folder").map(|e| e.expect("an entry").path()).collect();
    seeds.sort();
    assert!(!seeds.is_empty(), "no seed in {dir:?}");
    for seed in seeds {
        let bytes = std::fs::read(&seed).expect("a seed");
        if let Err(m) = check_unsaved(&decode_unsaved(&bytes)) {
            panic!("{seed:?}: {m:?}");
        }
    }
}

/// Operations encoded decode to themselves, so a seed written from a sequence replays that sequence.
#[test]
fn encoded_unsaved_operations_decode_to_themselves() {
    let ops = every_unsaved_operation();
    assert_eq!(decode_unsaved(&encode_unsaved(&ops)), ops);
    let seed = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds-unsaved/every-operation");
    assert_eq!(
        std::fs::read(seed).expect("the seed of every operation"),
        encode_unsaved(&ops),
        "seeds-unsaved/every-operation is this sequence"
    );
}
