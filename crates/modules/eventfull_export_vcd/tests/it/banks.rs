//! Banks of digital signals: golden files, read back by another implementation.

use std::path::Path;

use eventfull_export_module::Module;
use eventfull_export_module::api::{LossKind, ShapeOwned};
use eventfull_export_testkit::{
    BankEnd, BankOp, BankTake, bank_name, bank_scope, bank_signal, block_text, check_blocks, check_module, golden, order,
};
use eventfull_export_vcd::{Vcd, VcdSignals};
use vcd::{Command, ScopeItem, TimescaleUnit, Value};

fn module() -> Module {
    Module::new("tech.vhrd.vcd", "VCD", "1.0.0", "MIT").format(Vcd).block_format(VcdSignals)
}

/// A clock, a bus of four wires and an interrupt that is not recorded for a while, in two scopes.
fn small() -> BankTake {
    use BankOp::{Lose, Set};
    let def = ww_tape::bank::LevelsDefOwned {
        signals: vec![bank_signal(1, "wire"), bank_signal(4, ""), bank_signal(1, "")],
        scopes: vec![bank_scope(0, "top", "module"), bank_scope(1, "core", "")],
        names: vec![
            bank_name(0, 1, "clk", None),
            bank_name(1, 2, "data", Some((3, 0))),
            bank_name(2, 2, "irq", None),
        ],
        value_names: Vec::new(),
        early: 0,
    };
    let ops = vec![
        Set(0, 10, "0"),
        Set(1, 10, "zzzz"),
        Set(2, 10, "1"),
        Set(0, 20, "1"),
        Set(1, 20, "10xz"),
        Set(0, 30, "0"),
        Lose(2, 30),
        Set(0, 40, "1"),
        Set(1, 40, "LH01"),
        Set(2, 50, "1"),
    ];
    BankTake {
        def,
        runs: vec![(ops, 60)],
        ends: BankEnd::Closed,
        is_cut_often: false,
    }
}

/// 70 signals of one wire without names: every other one high, and the last one changes.
fn wide() -> BankTake {
    let def = ww_tape::bank::LevelsDefOwned {
        signals: (0..70).map(|_| bank_signal(1, "")).collect(),
        scopes: Vec::new(),
        names: Vec::new(),
        value_names: Vec::new(),
        early: 0,
    };
    let mut ops: Vec<BankOp> = (0..70).map(|n| BankOp::Set(n, 10, if n % 2 == 0 { "1" } else { "0" })).collect();
    ops.push(BankOp::Set(69, 20, "1"));
    BankTake {
        def,
        runs: vec![(ops, 30)],
        ends: BankEnd::Closed,
        is_cut_often: false,
    }
}

/// The file of `take`, and what it lost.
fn written(take: &BankTake) -> (String, Vec<LossKind>) {
    let module = module();
    let (file, done) = block_text(&module, &order(&module, "vcd-signals", "Test"), take.in_memory());
    (file, done.losses.iter().map(|loss| loss.kind).collect())
}

fn compare(name: &str, file: &str) {
    golden(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name), file.as_bytes());
}

#[test]
fn the_bank_formats_pass_the_checks_of_every_format() {
    check_module(&module());
    check_blocks(&module());
}

#[test]
fn a_bank_with_x_z_a_bus_and_a_gap_as_it_is_written() {
    let (file, losses) = written(&small());
    compare("bank.vcd", &file);
    // the time without a recording, and the weak levels
    assert_eq!(losses, [LossKind::NotHeld, LossKind::NotHeld]);
}

#[test]
fn more_than_64_signals_of_a_bank_as_they_are_written() {
    let (file, losses) = written(&wide());
    compare("bank_wide.vcd", &file);
    assert_eq!(losses, [LossKind::Renamed]);
}

#[test]
fn a_bank_reads_back_as_it_was() {
    let (file, _) = written(&small());
    let mut parser = vcd::Parser::new(file.as_bytes());
    let header = parser.parse_header().expect("a header");
    assert_eq!(header.timescale, Some((1, TimescaleUnit::NS)));
    let mut vars = Vec::new();
    let mut scopes: Vec<&ScopeItem> = header.items.iter().collect();
    while let Some(item) = scopes.pop() {
        match item {
            ScopeItem::Scope(scope) => scopes.extend(&scope.items),
            ScopeItem::Var(var) => vars.push((var.code, var.reference.clone(), var.size)),
            _ => {}
        }
    }
    let name_of = |code| {
        let (_, name, _) = vars.iter().find(|(known, ..)| *known == code).expect("a declared signal");
        name.clone()
    };
    let (mut data, mut time) = (Vec::new(), 0);
    for command in parser {
        match command.expect("a command") {
            Command::Timestamp(at) => time = at,
            Command::ChangeVector(code, value) => {
                assert_eq!(name_of(code), "data");
                data.push((time, value.iter().collect::<Vec<_>>()));
            }
            _ => {}
        }
    }
    let (low, high, x, z) = (Value::V0, Value::V1, Value::X, Value::Z);
    assert_eq!(
        data,
        [
            (10, vec![z, z, z, z]),
            (20, vec![high, low, x, z]),
            (40, vec![low, high, low, high])
        ]
    );
    assert!(vars.iter().any(|(_, name, size)| name == "data" && *size == 4), "{vars:?}");
}

/// The small bank, its run left as `ends` says, exported to tick 100: what came is written, then `x`. Gives the text of
/// the loss that says why.
fn ended_early(ends: BankEnd) -> String {
    let mut source = BankTake { ends, ..small() }.in_memory();
    let ShapeOwned::SignalBlocks { end, .. } = &mut source.track.shape else {
        panic!("a bank: {:?}", source.track.shape);
    };
    *end = 100;
    let module = module();
    let (file, done) = block_text(&module, &order(&module, "vcd-signals", "Test"), source);
    assert!(file.contains("#50\n1#\n"), "the last change that came: {file}");
    assert!(file.ends_with("x!\nbxxxx \"\nx#\n#100\n"), "x to the end of the span: {file}");
    let kinds: Vec<_> = done.losses.iter().map(|loss| loss.kind).collect();
    assert_eq!(kinds, [LossKind::NotHeld, LossKind::NotHeld, LossKind::Cut]);
    done.losses.last().expect("a loss").text.clone()
}

#[test]
fn a_bank_of_an_aborted_run_is_written_and_says_why() {
    let why = ended_early(BankEnd::Aborted("the probe\nwas unplugged"));
    assert!(why.ends_with("the probe was unplugged"), "{why}");
}

#[test]
fn a_bank_of_a_run_cut_without_a_close_is_written_and_says_so() {
    let why = ended_early(BankEnd::Cut);
    assert!(why.contains("without closing the run"), "{why}");
}
