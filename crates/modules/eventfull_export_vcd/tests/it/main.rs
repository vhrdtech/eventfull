//! The dump, against a golden file and read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

mod banks;

use std::path::Path;

use eventfull_export_module::Module;
use eventfull_export_module::api::{Clock, DataOwned, Level, LevelsOwned, LossKind, Ratio, ShapeOwned, TrackOwned};
use eventfull_export_module::settings::OriginSettings;
use eventfull_export_testkit::{Recorded, check, check_module, clock, order, pins, text, with};
use eventfull_export_vcd::{LEVEL_SIGNALS_MAX, Vcd};
use vcd::{Command, ScopeItem, TimescaleUnit, Value};

fn module() -> Module {
    Module::new("tech.vhrd.vcd", "VCD", "1.0.0", "MIT").format(Vcd)
}

/// A track of `signals` on a clock of `num / den` ticks a second, with `changes` and `end`.
fn levels((num, den): (u64, u64), signals: &[&str], changes: &[(i64, u16, Level)], end: i64) -> Recorded {
    let block = DataOwned::Levels(LevelsOwned {
        ticks: changes.iter().map(|(tick, ..)| *tick).collect(),
        signals: changes.iter().map(|(_, signal, _)| *signal).collect(),
        levels: changes.iter().map(|(.., level)| *level).collect(),
    });
    let track = TrackOwned {
        name: "Pins".to_owned(),
        source: "bench".to_owned(),
        clock: Clock { ticks_per_second: Ratio { num, den }, start: 0, ..clock() },
        facts: Vec::new(),
        shape: ShapeOwned::Levels {
            signals: signals.iter().map(|name| (*name).to_owned()).collect(),
            changes: None,
            end,
        },
    };
    let blocks = if changes.is_empty() { Vec::new() } else { vec![block] };
    Recorded::new(track, blocks)
}

fn written(source: Recorded) -> String {
    text(&module(), &order(&module(), "vcd", "Test"), source)
}

#[test]
fn the_format_passes_the_checks_of_every_format() {
    check_module(&module());
}

#[test]
fn the_pins_as_they_are_written() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join("pins.vcd");
    eventfull_export_testkit::golden(path, written(pins()).as_bytes());
}

/// The levels of `file` as another implementation reads them: the time, the name of the signal and its value.
fn read_back(file: &str) -> (Vec<(u64, String, Value)>, u64) {
    let mut parser = vcd::Parser::new(file.as_bytes());
    let header = parser.parse_header().expect("a header");
    let scope = header.items.iter().find_map(|item| match item {
        ScopeItem::Scope(scope) => Some(scope),
        _ => None,
    });
    let vars: Vec<_> = scope
        .expect("a scope")
        .items
        .iter()
        .filter_map(|item| match item {
            ScopeItem::Var(var) => Some((var.code, var.reference.clone())),
            _ => None,
        })
        .collect();
    let (mut changes, mut time) = (Vec::new(), 0);
    for command in parser {
        match command.expect("a command") {
            Command::Timestamp(at) => time = at,
            Command::ChangeScalar(code, value) => {
                let (_, name) = vars.iter().find(|(known, _)| *known == code).expect("a declared signal");
                changes.push((time, name.clone(), value));
            }
            _ => {}
        }
    }
    (changes, time)
}

#[test]
fn the_pins_read_back_as_they_were() {
    let file = written(pins());
    let header = vcd::Parser::new(file.as_bytes()).parse_header().expect("a header");
    assert_eq!(header.timescale, Some((10, TimescaleUnit::PS)));
    let (changes, last) = read_back(&file);
    let change = |time: u64, name: &str, value: Value| (time, name.to_owned(), value);
    let (scl, sda, irq) = ("SCL", "SDA__1_", "IRQ");
    let expected = [
        change(100_000_000_000, scl, Value::V1),
        change(100_000_000_000, sda, Value::V0),
        change(100_000_000_000, irq, Value::X),
        change(100_000_004_167, scl, Value::V0),
        change(100_000_004_167, sda, Value::V1),
        change(100_000_029_167, irq, Value::V1),
        change(125_000_000_000, scl, Value::X),
        change(125_000_000_000, sda, Value::X),
        change(125_000_000_000, irq, Value::X),
        change(150_000_000_000, scl, Value::V1),
    ];
    assert_eq!(changes, expected);
    assert_eq!(last, 200_000_000_000, "the end of the span is the last time");
}

#[test]
fn changed_names_and_rounded_times_are_told() {
    let order = order(&module(), "vcd", "Test");
    let verdict = check(&module(), &order, pins()).expect("pins are taken");
    let kinds: Vec<_> = verdict.losses.iter().map(|loss| loss.kind).collect();
    assert_eq!(kinds, [LossKind::Renamed, LossKind::Rounded]);
    let file = written(pins());
    assert!(file.contains("$comment SDA__1_ is SDA [1] $end\n"), "{file}");
    assert!(file.contains("$comment Threshold: 1.65 V $end\n"), "{file}");
}

#[test]
fn two_signals_never_get_one_name() {
    let given = || levels((1_000, 1), &["SDA_1", "SDA 1", "SDA_1"], &[], 1);
    let file = written(given());
    for line in ["wire 1 ! SDA_1", "wire 1 \" SDA_1_2", "wire 1 # SDA_1_3"] {
        assert!(file.contains(&format!("$var {line} $end\n")), "{file}");
    }
    assert!(file.contains("$comment SDA_1_3 is SDA_1 $end\n"), "{file}");
    let verdict = check(&module(), &order(&module(), "vcd", "Test"), given()).expect("taken");
    assert_eq!(verdict.losses.iter().map(|loss| loss.kind).collect::<Vec<_>>(), [LossKind::Renamed]);
}

#[test]
fn a_track_without_a_source_has_a_scope_and_loses_nothing() {
    let given = || {
        let mut given = levels((1_000, 1), &["a"], &[], 1);
        given.track.source = String::new();
        given
    };
    let file = written(given());
    assert!(file.contains("$scope module levels $end\n"), "{file}");
    assert!(!file.contains("$comment"), "{file}");
    let verdict = check(&module(), &order(&module(), "vcd", "Test"), given()).expect("taken");
    assert!(verdict.losses.is_empty(), "{:?}", verdict.losses);
}

#[test]
fn facts_can_be_left_out() {
    let order = with(order(&module(), "vcd", "Test"), &OriginSettings { facts: false });
    let file = text(&module(), &order, pins());
    assert!(!file.contains("Threshold"), "{file}");
}

#[test]
fn a_span_without_an_edge_is_not_recorded_up_to_its_end() {
    let given = levels((1_000_000, 1), &["a", "b"], &[(5, 0, Level::NotRecorded), (5, 1, Level::NotRecorded)], 40);
    let file = written(given);
    assert!(file.ends_with("$enddefinitions $end\n#5\n$dumpvars\nx!\nx\"\n$end\n#40\n"), "{file}");
    let file = written(levels((1_000_000, 1), &["a"], &[], 40));
    assert!(file.ends_with("#0\n$dumpvars\nx!\n$end\n#40\n"), "{file}");
}

#[test]
fn the_timescale_is_the_coarsest_that_holds_every_tick() {
    let one = [(0, 0, Level::High)];
    for (rate, unit) in [
        ((1_000_000_000, 1), "1 ns"),
        ((100_000_000, 1), "10 ns"),
        ((1_000, 1), "1 ms"),
        ((1, 100), "100 s"),
        ((4, 1), "10 ms"),
        ((3, 1), "100 us"),
    ] {
        let file = written(levels(rate, &["a"], &one, 1));
        assert!(file.contains(&format!("$timescale {unit} $end\n")), "{rate:?}: {file}");
    }
}

#[test]
fn a_negative_tick_moves_time_zero_and_says_so() {
    let file = written(levels((1_000, 1), &["a"], &[(-3, 0, Level::Low)], 2));
    assert!(file.contains("$comment Time 0 is tick -3. $end\n"), "{file}");
    assert!(file.ends_with("#0\n$dumpvars\n0!\n$end\n#5\n"), "{file}");
}

#[test]
fn signals_past_the_94th_have_codes_of_two_characters() {
    let names: Vec<String> = (0..96).map(|n| format!("d{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let changes = [
        (0, 0, Level::High),
        (0, 93, Level::High),
        (5, 94, Level::High),
        (5, 95, Level::Low),
        (7, 93, Level::Low),
    ];
    let file = written(levels((1_000_000, 1), &names, &changes, 10));
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join("many.vcd");
    eventfull_export_testkit::golden(path, file.as_bytes());

    let (changes, last) = read_back(&file);
    let after: Vec<_> = changes.into_iter().filter(|(time, ..)| *time > 0).collect();
    let change = |time: u64, name: &str, value: Value| (time, name.to_owned(), value);
    assert_eq!(
        after,
        [
            change(5, "d94", Value::V1),
            change(5, "d95", Value::V0),
            change(7, "d93", Value::V0)
        ]
    );
    assert_eq!(last, 10);
}

#[test]
fn many_equal_names_are_numbered_in_their_order() {
    let names = vec!["pin"; 200];
    let file = written(levels((1_000, 1), &names, &[], 1));
    assert!(file.contains("$var wire 1 ! pin $end\n"), "{file}");
    assert!(file.contains(" pin_200 $end\n"), "{file}");
    assert!(!file.contains(" pin_201 $end\n"), "{file}");
}

#[test]
fn more_signals_than_a_dump_holds_are_refused() {
    let names = vec!["pin"; LEVEL_SIGNALS_MAX + 1];
    let order = order(&module(), "vcd", "Test");
    let refused = check(&module(), &order, levels((1_000, 1), &names, &[], 1));
    let said = format!("{:?}", refused.expect_err("too many signals"));
    assert!(said.contains("1 to 1024"), "{said}");
}
