//! The fuzz target `call-answers` over its seeds.

use std::fs;
use std::path::Path;

use eventfull_call_trial::{Answers, answers};

/// What comes of the honest module.
const HONEST: Answers = Answers { linked: true, answered: 2, right: 2, reported: true, edits: 0 };

/// `raw-*` are the bytes themselves, `cut-*` the honest module up to a byte, `honest*` without an edit.
#[test]
fn every_seed_of_an_answer_ends_with_an_answer_or_an_error() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let mut seeds: Vec<_> = fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    seeds.sort();
    assert!(!seeds.is_empty(), "no seed in {folder:?}");
    for path in seeds {
        let seed = path.file_name().unwrap().to_string_lossy().into_owned();
        let seen = answers(&fs::read(&path).unwrap()).unwrap_or_else(|hang| panic!("{seed}: {hang}"));
        let is_edited = !seed.starts_with("raw-") && !seed.starts_with("honest");
        // a seed past the end of what the module sends would replay the honest module
        assert_eq!(seen.edits > 0, is_edited, "{seed}: {seen:?}");
        if seed.starts_with("raw-") {
            assert!(!seen.linked, "{seed}: {seen:?}");
        }
        if seed.starts_with("cut-") {
            // what comes before the end is honest, so an answer is the right one or none
            assert_eq!(seen.right, seen.answered, "{seed}: {seen:?}");
            assert!(seen.answered < HONEST.answered, "{seed}: {seen:?}");
        }
        if seed.starts_with("honest") {
            assert_eq!(seen, HONEST, "{seed}");
        }
    }
}

/// Without this, a target that never gets past the first byte would look fine.
#[test]
fn an_input_without_edits_is_the_honest_module() {
    for honest in [&[][..], &[0], &[2]] {
        assert_eq!(answers(honest), Ok(HONEST));
    }
    for nothing in [&[1][..], &[3]] {
        assert_eq!(answers(nothing), Ok(Answers::default()));
    }
}

/// The output of the module cut at every byte: an answer, or an error, and never a hang.
#[test]
fn an_output_cut_anywhere_never_hangs() {
    let mut whole = 0;
    for at in 0..u16::MAX {
        let [low, high] = at.to_le_bytes();
        let seen = answers(&[0, low, high, 3, 0]).unwrap_or_else(|hang| panic!("cut at {at}: {hang}"));
        assert_eq!(seen.right, seen.answered, "cut at {at}: {seen:?}");
        if seen.edits == 0 {
            whole = at;
            break;
        }
    }
    assert!(whole > 0, "the module sends more than expected");
}
