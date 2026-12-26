//! Pulses named by the rules of a text.

use eventfull_example_pipeline::{NameSettingsOwned, NamedOwned, Pulse, module};
use eventfull_pipeline::{Error, Spot};
use eventfull_pipeline_testkit::{Recording, Tape, check_pipeline, job};
use eventfull_time::Tick;

use crate::PROGRAM;

/// A pulse of each height, 10 us long, one every 50 us.
fn pulses(heights: &[u16]) -> Recording {
    let pulse = |(start, height): (i64, &u16)| (Tick(start)..Tick(start + 10_000), Pulse { height: *height });
    Tape::new().items("pulses", (0..).step_by(50_000).zip(heights).map(pulse)).closed()
}

fn settings(rules: &str) -> NameSettingsOwned {
    NameSettingsOwned { rules: rules.to_owned() }
}

/// Why the rules cannot be used, and the line and the column of the mistake.
fn mistake(rules: &str) -> (String, u32, u32) {
    let tape = pulses(&[1]);
    let request = job("names", &settings(rules), (&tape, &[1]), &[true]);
    match module().check(&request).expect_err("a mistake in the rules") {
        Error::Setting { group, field, reason, spot: Some(Spot { line, column }) } => {
            assert_eq!((group.as_str(), field.as_str()), ("org.example.pipelines.names", "rules"));
            (reason, line, column)
        }
        other => panic!("not a place in the text: {other:?}"),
    }
}

#[test]
fn the_first_rule_that_fits_names_a_pulse() {
    let tape = pulses(&[0, 99, 100, 150, 201, 500]);
    let rules = settings("# in steps of the converter\nlow = 0..99\n\n  mid=100 .. 200\nrest = 0..400");
    let given = check_pipeline(&module(), "names", &rules, (&tape, &[1]), &[true], Some(PROGRAM));
    let names = given.track("Names").read::<NamedOwned>();
    let names: Vec<_> = names.iter().map(|((start, end), named)| (*start, *end, named.name.as_str())).collect();
    let expected = [
        (0, 10_000, "low"),
        (50_000, 60_000, "low"),
        (100_000, 110_000, "mid"),
        (150_000, 160_000, "mid"),
        (200_000, 210_000, "rest"),
    ];
    assert_eq!(names, expected, "no rule fits the last pulse");
}

#[test]
fn a_mistake_in_the_text_has_its_line_and_column() {
    let cases = [
        ("low", 1, 4, "`=`"),
        ("low = 0..99\n = 1..2", 2, 1, "name"),
        ("# a comment\n\nlow = 99", 3, 6, "`..`"),
        ("low = x..99", 1, 7, "whole number"),
        ("low = 0..70000", 1, 10, "whole number"),
        ("low = 9.. 3", 1, 10, "less than"),
        // a character of two bytes is one column
        ("höhe = x..9", 1, 8, "whole number"),
    ];
    for (rules, line, column, says) in cases {
        let (reason, at_line, at_column) = mistake(rules);
        assert_eq!((at_line, at_column), (line, column), "{rules:?}: {reason}");
        assert!(reason.contains(says), "{rules:?}: {reason}");
    }
}

#[test]
fn too_many_rules_are_refused_at_the_first_too_many() {
    let (reason, line, column) = mistake(&"low = 0..1\n".repeat(101));
    assert_eq!((line, column), (101, 1), "{reason}");
}
