//! The layers kept from entry to entry (CORE-289): after each of random operations they are those made from nothing.

use eventfull_store_ops::{LAYER_TRACKS, LayerOp, check_layers};
use proptest::prelude::*;

fn op() -> impl Strategy<Value = LayerOp> {
    let n = || any::<u8>();
    let bits = || 1..1_u8 << LAYER_TRACKS;
    prop_oneof![
        4 => (prop::bool::weighted(0.4), prop::bool::weighted(0.3)).prop_map(|(unsaved, memory)| LayerOp::Begin { unsaved, memory }),
        2 => n().prop_map(|run| LayerOp::Close { run }),
        12 => (n(), bits(), prop::option::weighted(0.8, 0..60_u8), prop::bool::weighted(0.2))
            .prop_map(|(run, tracks, from, beside)| LayerOp::Put { run, tracks, from, beside }),
        2 => n().prop_map(|run| LayerOp::Prepare { run }),
        2 => (n(), n()).prop_map(|(show, hide)| LayerOp::Swap { show, hide }),
        3 => (n(), bits()).prop_map(|(put, tracks)| LayerOp::Withdraw { put, tracks }),
        2 => (n(), n()).prop_map(|(run, track)| LayerOp::Pin { run, track }),
        1 => (n(), n()).prop_map(|(run, track)| LayerOp::Unpin { run, track }),
        3 => Just(LayerOp::Undo),
        2 => Just(LayerOp::Redo),
        1 => n().prop_map(|run| LayerOp::Delete { run }),
        1 => n().prop_map(|run| LayerOp::Restore { run }),
        2 => n().prop_map(|run| LayerOp::Save { run }),
        1 => n().prop_map(|run| LayerOp::Discard { run }),
        2 => (any::<bool>(), any::<bool>()).prop_map(|(other, whole)| LayerOp::Refer { other, whole }),
        1 => any::<bool>().prop_map(|other| LayerOp::Detach { other }),
        1 => any::<bool>().prop_map(|other| LayerOp::OtherGrows { other }),
        1 => Just(LayerOp::Compact),
        1 => Just(LayerOp::Reopen),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    /// Whatever the entries, the layers kept and gone on with are those a build from nothing gives.
    #[test]
    fn kept_layers_are_those_made_from_nothing(ops in prop::collection::vec(op(), 1..50)) {
        let checked = check_layers(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// A sequence that does each operation at least once, so that the check looks at what it is for.
#[test]
fn the_check_reaches_what_it_checks() {
    let put = |run, from| LayerOp::Put { run, tracks: 7, from, beside: false };
    let ops = [
        LayerOp::Begin { unsaved: false, memory: true },
        put(0, Some(0)),
        put(0, Some(20)),
        LayerOp::Put { run: 0, tracks: 1, from: Some(40), beside: true },
        LayerOp::Begin { unsaved: true, memory: false },
        put(1, Some(5)),
        put(0, Some(30)),
        LayerOp::Refer { other: false, whole: false },
        LayerOp::Refer { other: true, whole: true },
        LayerOp::OtherGrows { other: true },
        LayerOp::Save { run: 1 },
        LayerOp::Close { run: 1 },
        put(1, Some(50)),
        LayerOp::Pin { run: 0, track: 1 },
        put(0, None),
        LayerOp::Undo,
        LayerOp::Redo,
        LayerOp::Undo,
        LayerOp::Unpin { run: 0, track: 1 },
        LayerOp::Prepare { run: 0 },
        LayerOp::Swap { show: 0, hide: 0 },
        LayerOp::Withdraw { put: 0, tracks: 2 },
        LayerOp::Begin { unsaved: true, memory: false },
        put(2, None),
        LayerOp::Discard { run: 2 },
        LayerOp::Close { run: 0 },
        // the run saved lies in a file of its own, where this project deletes nothing
        LayerOp::Delete { run: 0 },
        LayerOp::Restore { run: 0 },
        LayerOp::Detach { other: false },
        LayerOp::Delete { run: 0 },
        LayerOp::Compact,
        LayerOp::Reopen,
        LayerOp::Begin { unsaved: false, memory: false },
        put(2, None),
    ];
    let seen = check_layers(&ops).unwrap_or_else(|m| panic!("{m:?}"));
    assert_eq!(seen.refused, [], "the store did every one: {seen:?}");
    assert!(seen.deepest >= 5 && seen.apart > 0, "{seen:?}");
}
