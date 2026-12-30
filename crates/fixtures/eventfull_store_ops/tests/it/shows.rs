//! The property test and the fuzz corpus of puts shown and hidden by one entry (CORE-259).

use eventfull_store_ops::{Change, PutAs, SHOW_RUNS, ShowOp, check_shows, decode_shows, encode_shows};
use proptest::prelude::*;

fn op() -> impl Strategy<Value = ShowOp> {
    let change = || prop_oneof![4 => Just(Change::Keep), 3 => Just(Change::Put), 1 => Just(Change::Remove)];
    let run = || 0..SHOW_RUNS as u8;
    // few puts at once, as a call is refused for one that is not as it says
    let mask = || prop_oneof![1 => Just(0u8), 3 => run().prop_map(|n| 1 << n), 1 => (run(), run()).prop_map(|(a, b)| 1 << a | 1 << b)];
    let put = prop_oneof![1 => Just(PutAs::Unput), 4 => Just(PutAs::Withheld), 2 => Just(PutAs::Shown)];
    prop_oneof![
        6 => put.prop_map(|put| ShowOp::Write { put }),
        12 => (mask(), mask(), change(), change(), any::<bool>())
            .prop_map(|(show, hide, item, path, new_item)| ShowOp::Show { show, hide, item, path, new_item }),
        6 => Just(ShowOp::Undo),
        4 => Just(ShowOp::Redo),
        1 => run().prop_map(|run| ShowOp::Withdraw { run }),
        1 => change().prop_map(|change| ShowOp::Item { change }),
        1 => change().prop_map(|change| ShowOp::Path { change }),
        1 => run().prop_map(|run| ShowOp::Delete { run }),
        2 => Just(ShowOp::Cut),
        1 => Just(ShowOp::EndUndo),
        1 => Just(ShowOp::Compact),
        2 => run().prop_map(|run| ShowOp::CompactRun { run }),
        1 => Just(ShowOp::Trim),
        2 => Just(ShowOp::Open),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    /// Whatever the operations, a project shows, holds back and finds left over what the model says.
    #[test]
    fn a_project_shows_what_the_model_does(ops in prop::collection::vec(op(), 1..40)) {
        let checked = check_shows(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// A sequence of every operation. `seeds-shows/every-operation` is its bytes.
fn every_show_operation() -> Vec<ShowOp> {
    let write = |put| ShowOp::Write { put };
    let show = |show, hide, item, path, new_item| ShowOp::Show { show, hide, item, path, new_item };
    vec![
        // an import of a run and a copy, over an old one
        write(PutAs::Shown),
        write(PutAs::Withheld),
        write(PutAs::Withheld),
        write(PutAs::Unput),
        ShowOp::Item { change: Change::Put },
        show(0b110, 0b1, Change::Put, Change::Put, true),
        ShowOp::Open,
        ShowOp::Undo,
        ShowOp::Cut,
        ShowOp::Open,
        ShowOp::Redo,
        // refused: shown already, and the item was changed since
        show(0b10, 0, Change::Put, Change::Keep, false),
        ShowOp::Item { change: Change::Remove },
        ShowOp::Undo,
        // hidden, shown again by an undo and hidden once more, then left to the slots alone
        show(0, 0b10, Change::Keep, Change::Remove, false),
        ShowOp::Undo,
        ShowOp::Redo,
        write(PutAs::Withheld),
        ShowOp::EndUndo,
        ShowOp::Undo,
        ShowOp::Open,
        show(0b10010, 0b100, Change::Keep, Change::Put, false),
        ShowOp::Path { change: Change::Put },
        ShowOp::Delete { run: 2 },
        ShowOp::Compact,
        ShowOp::Undo,
        write(PutAs::Withheld),
        ShowOp::Withdraw { run: 5 },
        ShowOp::Trim,
        write(PutAs::Withheld),
        show(0b100_0000, 0, Change::Keep, Change::Keep, true),
        ShowOp::Undo,
        ShowOp::Open,
        // a shown put goes with its run: the redo of it is stepped over, the edit before it is undone
        show(0, 0, Change::Put, Change::Keep, false),
        write(PutAs::Withheld),
        show(0b1000_0000, 0, Change::Keep, Change::Keep, false),
        ShowOp::CompactRun { run: 7 },
        ShowOp::Undo,
        ShowOp::CompactRun { run: 7 },
        ShowOp::Redo,
        ShowOp::Undo,
        // redone and undone over a cut, until undo is ended
        ShowOp::Cut,
        ShowOp::Redo,
        ShowOp::EndUndo,
        ShowOp::Undo,
    ]
}

#[test]
fn every_show_operation_once() {
    let seen = check_shows(&every_show_operation()).expect("as the model");
    let counts = seen.map(|s| (s.shown, s.turned, s.refused, s.trims));
    // shown, undone or redone, refused, trims: in a folder, a cut and an open let go of what was before them
    assert_eq!(counts, [(6, 8, 7, 0), (6, 6, 8, 1)]);
}

#[test]
fn every_show_seed_holds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds-shows");
    let mut seeds: Vec<_> = std::fs::read_dir(&dir).expect("the seeds folder").map(|e| e.expect("an entry").path()).collect();
    seeds.sort();
    assert!(!seeds.is_empty(), "no seed in {dir:?}");
    for seed in seeds {
        let bytes = std::fs::read(&seed).expect("a seed");
        if let Err(m) = check_shows(&decode_shows(&bytes)) {
            panic!("{seed:?}: {m:?}");
        }
    }
}

/// Operations encoded decode to themselves, so a seed written from a sequence replays that sequence.
#[test]
fn encoded_show_operations_decode_to_themselves() {
    let ops = every_show_operation();
    assert_eq!(decode_shows(&encode_shows(&ops)), ops);
    let seed = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds-shows/every-operation");
    assert_eq!(
        std::fs::read(seed).expect("the seed of every operation"),
        encode_shows(&ops),
        "seeds-shows/every-operation is this sequence"
    );
}
