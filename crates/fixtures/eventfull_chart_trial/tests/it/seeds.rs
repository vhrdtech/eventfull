//! The fuzz target `chart-drawing` over its seeds.

use std::path::Path;

use eventfull_chart_trial::{Seen, drawing};

#[test]
fn every_seed_is_drawn_or_refused() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let mut seeds: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    seeds.sort();
    assert!(seeds.len() >= 10, "the seeds are gone");
    for seed in seeds {
        let name = seed.file_name().unwrap().to_string_lossy().into_owned();
        let seen = drawing(&std::fs::read(&seed).unwrap());
        if name.starts_with("honest-") {
            assert_eq!(seen, Seen { edits: 0, read: true, checked: true, drawn: true, pictured: true }, "{name}");
        } else if name.starts_with("raw-") {
            assert!(seen.pictured, "{name}: {seen:?}");
        } else if name.starts_with("list-") {
            assert!(seen.read, "{name}: {seen:?}");
        } else if name.starts_with("refused-") {
            assert!(!seen.checked, "{name}: {seen:?}");
        }
    }
}
