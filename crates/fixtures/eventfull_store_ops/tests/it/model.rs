//! The property test: random operations on a memory store and a file store read as the model says.

use eventfull_store_ops::{Op, PAYLOAD_BYTES_MAX, check};
use proptest::prelude::*;

/// One random operation: pushes most often, starts in a small range so items collide and come late.
fn op() -> impl Strategy<Value = Op> {
    let push = (
        any::<u8>(),
        any::<u8>(),
        0u16..400,
        0u8..20,
        any::<u8>(),
        prop::collection::vec(any::<u8>(), 0..=PAYLOAD_BYTES_MAX),
    )
        .prop_map(|(run, track, start, len, flags, payload)| Op::Push { run, track, start, len, flags, payload });
    prop_oneof![
        2 => Just(Op::Begin),
        3 => (any::<u8>(), any::<bool>()).prop_map(|(run, spans)| Op::Track { run, spans }),
        20 => push,
        2 => any::<u8>().prop_map(|run| Op::Seal { run }),
        1 => any::<u8>().prop_map(|run| Op::Close { run }),
        1 => any::<u8>().prop_map(|run| Op::Reopen { run }),
        1 => Just(Op::Cut),
        2 => Just(Op::Snapshot),
        2 => Just(Op::Read),
        1 => Just(Op::Spill),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    /// Whatever the operations, a memory store and a file store read every run's items as the model holds them,
    /// live and closed, the late ones through backfill runs.
    #[test]
    fn a_memory_store_and_a_file_store_read_as_the_model(ops in prop::collection::vec(op(), 1..80)) {
        let checked = check(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// A sequence that touches every operation: runs, tracks, late items, seals, a close, a reopen, cuts, snapshots,
/// reads, and spills of a run being written, the second a move. `seeds/every-operation` is its bytes.
pub(crate) fn every_operation() -> Vec<Op> {
    let push = |track, start, payload: &[u8]| Op::Push {
        run: 0,
        track,
        start,
        len: 3,
        flags: 1,
        payload: payload.to_vec(),
    };
    vec![
        Op::Begin,
        Op::Track { run: 0, spans: true },
        Op::Track { run: 0, spans: false },
        push(0, 100, b"a"),
        push(0, 110, b"b"),
        push(1, 50, b"c"),
        push(0, 120, b"d"),
        push(0, 130, b"e"),
        push(0, 140, b"f"),
        Op::Seal { run: 0 },
        push(0, 10, b"late"),
        Op::Snapshot,
        Op::Cut,
        Op::Read,
        Op::Spill,
        push(0, 150, b"g"),
        push(0, 15, b"late again"),
        Op::Snapshot,
        Op::Read,
        Op::Close { run: 0 },
        Op::Read,
        Op::Reopen { run: 0 },
        push(0, 5, b"later"),
        push(0, 500, b"new"),
        Op::Spill,
        Op::Snapshot,
        Op::Begin,
        Op::Track { run: 1, spans: false },
        Op::Push {
            run: 1,
            track: 0,
            start: 7,
            len: 0,
            flags: 0,
            payload: Vec::new(),
        },
        Op::Read,
    ]
}

#[test]
fn every_operation_once() {
    check(&every_operation()).expect("the stores read as the model");
}
