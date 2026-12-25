//! The property test and the fuzz corpus of comments on the clocks of runs that go and come back (CORE-235).

use eventfull_store_ops::{MarkOp, Written, check_marks, decode_marks, encode_marks};
use proptest::prelude::*;

fn op() -> impl Strategy<Value = MarkOp> {
    let how = prop_oneof![5 => Just(Written::Saved), 2 => Just(Written::Unsaved), 2 => Just(Written::Idle), 1 => Just(Written::Module)];
    let library = || prop::bool::weighted(0.3);
    let run = || 0..3u8;
    prop_oneof![
        8 => (library(), run(), any::<bool>(), 0..3u8, how)
            .prop_map(|(library, run, key, exponent, how)| MarkOp::Write { library, run, key, exponent, how }),
        6 => (library(), run(), any::<bool>()).prop_map(|(library, run, key)| MarkOp::Comment { library, run, key }),
        2 => (library(), any::<u8>()).prop_map(|(library, comment)| MarkOp::Delete { library, comment }),
        2 => library().prop_map(|library| MarkOp::TakeBack { library }),
        3 => library().prop_map(|library| MarkOp::Cut { library }),
        3 => library().prop_map(|library| MarkOp::Trim { library }),
        2 => any::<bool>().prop_map(|whole| MarkOp::Refer { whole }),
        1 => Just(MarkOp::LetGo),
        3 => run().prop_map(|run| MarkOp::Show { run }),
        2 => Just(MarkOp::Refresh),
        2 => run().prop_map(|run| MarkOp::Save { run }),
        2 => run().prop_map(|run| MarkOp::Discard { run }),
        1 => library().prop_map(|library| MarkOp::Undo { library }),
        2 => library().prop_map(|library| MarkOp::Open { library }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    /// Whatever becomes of a clock's run, a comment on the clock stays on it.
    #[test]
    fn a_comment_stays_on_its_clock(ops in prop::collection::vec(op(), 1..40)) {
        let checked = check_marks(&ops);
        prop_assert!(checked.is_ok(), "{checked:?}");
    }
}

/// A sequence of every operation, each of which the stores take. `seeds-marks/every-operation` is its bytes.
fn every_mark_operation() -> Vec<MarkOp> {
    let write = |library, run, exponent, how| MarkOp::Write { library, run, key: false, exponent, how };
    let comment = |library, run| MarkOp::Comment { library, run, key: false };
    vec![
        // a trimmed run whose comment is taken back, shown again from the library
        write(false, 0, 0, Written::Saved),
        comment(false, 0),
        MarkOp::Cut { library: false },
        MarkOp::Delete { library: false, comment: 0 },
        MarkOp::Trim { library: false },
        MarkOp::TakeBack { library: false },
        write(true, 0, 0, Written::Saved),
        MarkOp::Refresh,
        MarkOp::Refer { whole: false },
        MarkOp::LetGo,
        MarkOp::Refer { whole: false },
        MarkOp::Show { run: 0 },
        MarkOp::Open { library: false },
        // unsaved runs, one discarded and one saved
        write(false, 1, 1, Written::Unsaved),
        comment(false, 1),
        MarkOp::Discard { run: 1 },
        write(false, 2, 2, Written::Unsaved),
        comment(false, 2),
        MarkOp::Save { run: 2 },
        MarkOp::Open { library: false },
        // a run of the library, which trims it
        write(true, 1, 0, Written::Module),
        MarkOp::Refresh,
        MarkOp::Refer { whole: true },
        comment(false, 1),
        comment(true, 1),
        MarkOp::Cut { library: true },
        MarkOp::Trim { library: true },
        MarkOp::Undo { library: false },
        write(true, 2, 0, Written::Idle),
        MarkOp::Open { library: true },
    ]
}

#[test]
fn every_mark_operation_once() {
    let seen = check_marks(&every_mark_operation()).expect("each comment on its clock");
    assert_eq!((seen.comments, seen.refused, seen.trims), (5, 0, 2), "{seen:?}");
    assert!(seen.runs_gone > 0, "{seen:?}");
}

#[test]
fn every_mark_seed_holds() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds-marks");
    let mut seeds: Vec<_> = std::fs::read_dir(&dir).expect("the seeds folder").map(|e| e.expect("an entry").path()).collect();
    seeds.sort();
    assert!(!seeds.is_empty(), "no seed in {dir:?}");
    for seed in seeds {
        let bytes = std::fs::read(&seed).expect("a seed");
        if let Err(m) = check_marks(&decode_marks(&bytes)) {
            panic!("{seed:?}: {m:?}");
        }
    }
}

/// Operations encoded decode to themselves, so a seed written from a sequence replays that sequence.
#[test]
fn encoded_mark_operations_decode_to_themselves() {
    let ops = every_mark_operation();
    assert_eq!(decode_marks(&encode_marks(&ops)), ops);
    let seed = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds-marks/every-operation");
    assert_eq!(
        std::fs::read(seed).expect("the seed of every operation"),
        encode_marks(&ops),
        "seeds-marks/every-operation is this sequence"
    );
}
