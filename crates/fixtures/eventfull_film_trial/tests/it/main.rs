//! The seeds of the fuzz corpus, replayed.

use std::path::Path;

#[test]
fn every_seed_is_taken_or_refused() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let mut count = 0;
    for seed in std::fs::read_dir(seeds).expect("the folder of the seeds") {
        eventfull_film_trial::damage(&std::fs::read(seed.expect("a seed").path()).expect("read"));
        count += 1;
    }
    assert!(count >= 8, "{count} seeds");
}
