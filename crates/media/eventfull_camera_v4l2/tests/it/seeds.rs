//! The seeds of the fuzz target `camera-replies`, each run through its body.

use std::fs;
use std::path::Path;

use eventfull_camera_v4l2::fuzz::replies;

#[test]
fn every_seed_runs() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let mut seen = Vec::new();
    for entry in fs::read_dir(seeds).expect("the seeds") {
        let path = entry.expect("a seed").path();
        seen.push(replies(&fs::read(&path).expect("a seed")));
    }
    assert!(seen.iter().any(|seen| seen.offers.is_none()), "one is refused");
    assert!(
        seen.iter().any(|seen| seen.offers.is_some_and(|offers| offers > 1) && seen.controls > 1),
        "one offers"
    );
    assert!(seen.iter().any(|seen| seen.frames > 1 && seen.events > 1), "one streams: {seen:?}");
}
