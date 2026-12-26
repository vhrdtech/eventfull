//! What the reader makes of files.

use std::path::Path;

use eventfull_example_reader::{Decimal, LogSettings, module};
use eventfull_reader_module::api::Extent;
use eventfull_reader_module::tables::ConditionValueOwned;
use eventfull_reader_module::value;
use eventfull_table_testkit::{Sample, check_readers, check_readers_program, read_all};

/// A made file with a condition, a note, a missing temperature and a marker line.
const LOG: &[u8] = b"TLOG 1\nambient=21.5\ncomment=Heater on a copper block\n---\n0;20.1\n1;20.4\n!heater off\n2;\n";

const SAMPLE: Sample<'static> = Sample { reader: "tlog", name: "block.tlg", bytes: LOG };

#[test]
fn the_reader_keeps_the_contract() {
    check_readers(&module(), &[SAMPLE], &[]);
}

#[test]
fn the_program_keeps_the_contract() {
    check_readers_program(Path::new(env!("CARGO_BIN_EXE_thermolog_reader")), &[SAMPLE], &[]);
}

#[test]
fn a_file_gives_its_table() {
    let module = module();
    let info = &module.readers().readers[0];
    let settings = vec![value(&LogSettings::default()).unwrap()];
    let (found, blocks, _) = read_all(&module, info, "block.tlg", LOG, settings).unwrap();

    let ambient = &found.parts[0].conditions[0].value;
    assert_eq!(*ambient, ConditionValueOwned::Number { value: 21.5, unit: "°C".to_owned() });
    assert_eq!(found.notes[0].text, "The file says: Heater on a copper block");
    assert_eq!(found.notes[1].text, "Readings without a temperature: 1.");
    assert_eq!(found.left_out[0].at, Some(Extent { at: 71, len: 11 }));
    assert_eq!(blocks[0].columns[0].as_numbers().unwrap(), [0.0, 1.0, 2.0]);
    let temperatures = blocks[0].columns[1].as_numbers().unwrap();
    assert_eq!(temperatures[..2], [20.1, 20.4]);
    assert!(temperatures[2].is_nan());
}

#[test]
fn the_setting_says_how_numbers_are_written() {
    let module = module();
    let info = &module.readers().readers[0];
    let file = b"TLOG 1\r\n---\r\n0;20,5\r\n";
    let read = |decimal| {
        let settings = vec![value(&LogSettings { decimal }).unwrap()];
        read_all(&module, info, "comma.tlg", file, settings)
    };
    let (_, blocks, _) = read(Decimal::Comma).unwrap();
    assert_eq!(blocks[0].columns[1].as_numbers().unwrap(), [20.5]);
    assert!(read(Decimal::Point).is_err());
}

#[test]
fn a_damaged_file_is_refused() {
    let module = module();
    let info = &module.readers().readers[0];
    for file in [
        &b"TLOG 1\n0;1\n"[..],
        b"TLOG 1\n---\n0 1\n",
        b"TLOG 1\n---\ninf;1\n",
        b"TLOG 1\n---\n0;\xff\n",
    ] {
        let settings = vec![value(&LogSettings::default()).unwrap()];
        assert!(read_all(&module, info, "bad.tlg", file, settings).is_err(), "{file:?}");
    }
}
