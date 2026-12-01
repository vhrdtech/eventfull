//! The fuzz target's corpus, replayed: every file of `seeds/` run as the fuzz target runs it.

use eventfull_store_ops::{decode, encode};

#[test]
fn every_seed_reads_as_the_model() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let mut seeds: Vec<_> = std::fs::read_dir(&dir).expect("the seeds folder").map(|e| e.expect("an entry").path()).collect();
    seeds.sort();
    assert!(!seeds.is_empty(), "no seed in {dir:?}");
    for seed in seeds {
        let bytes = std::fs::read(&seed).expect("a seed");
        if let Err(m) = eventfull_store_ops::check(&decode(&bytes)) {
            panic!("{seed:?}: {m:?}");
        }
    }
}

/// Operations encoded decode to themselves, so a seed written from a sequence replays that sequence.
#[test]
fn encoded_operations_decode_to_themselves() {
    let ops = crate::model::every_operation();
    assert_eq!(decode(&encode(&ops)), ops);
    let seed = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds/every-operation");
    assert_eq!(
        std::fs::read(seed).expect("the seed of every operation"),
        encode(&ops),
        "seeds/every-operation is this sequence"
    );
}
