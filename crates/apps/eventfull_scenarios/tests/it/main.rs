//! eventfull_scenarios' tests: every registered scenario runs headless at its test size and passes.

use eventfull_scenario::{Options, Size, entries, run};

/// The scenarios there are, by name. A new scenario adds its name here.
const EXPECTED: [&str; 3] = ["crash-recovery", "project-layers", "review-comments"];

// Linking the crate registers its scenarios.
use eventfull_scenarios as _;

#[test]
fn the_registry_holds_the_expected_scenarios() {
    let found: Vec<&str> = entries().iter().map(|e| e.name).collect();
    assert_eq!(found, EXPECTED);
}

#[test]
fn every_scenario_passes_at_test_size() {
    for entry in entries() {
        let r = run(entry, &Options { seed: 1, size: Size::Test, scratch: None }).expect("made");
        assert!(r.passed(), "{}: {:#?}", entry.name, r.failures());
        assert_eq!(
            r.steps.len(),
            ((entry.make)(&probe()).expect("made")).steps().len(),
            "{}: every step ran",
            entry.name
        );
    }
}

#[test]
fn a_run_repeats_its_metrics() {
    let entry = eventfull_scenario::find("crash-recovery").expect("registered");
    let a = run(entry, &Options { seed: 7, size: Size::Test, scratch: None }).expect("made");
    let b = run(entry, &Options { seed: 7, size: Size::Test, scratch: None }).expect("made");
    let counts = |r: &eventfull_scenario::ScenarioRun| -> Vec<(String, f64)> {
        r.steps
            .iter()
            .flat_map(|s| s.metrics.iter().filter(|m| m.unit != "ms").map(|m| (m.name.clone(), m.value)))
            .collect()
    };
    assert_eq!(counts(&a), counts(&b), "the same seed writes the same");
}

fn probe() -> eventfull_scenario::Setup<'static> {
    eventfull_scenario::Setup {
        seed: 1,
        size: Size::Test,
        scratch: std::path::Path::new("/nonexistent"),
    }
}
