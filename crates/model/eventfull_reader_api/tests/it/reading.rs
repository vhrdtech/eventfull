//! A made file read: two curves with their conditions, a map, and what was left out.

use eventfull_reader_api::{AxisPlacesOwned, Extent, FoundOwned, PartShapeOwned, RestOwned, Sure};
use eventfull_table_api::{CellsOwned, ConditionValueOwned, JobErrorOwned, ValuesOwned};

use crate::host::{Read, Stopped, read, recognise};
use crate::module::Module;

fn block(tag: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
    let len = u32::try_from(bytes.len()).expect("short");
    [tag.as_slice(), &len.to_le_bytes(), bytes].concat()
}

fn named(name: &str) -> Vec<u8> {
    [&[u8::try_from(name.len()).expect("short")], name.as_bytes()].concat()
}

fn curve(name: &str, exposure: f64, rows: u16) -> Vec<u8> {
    let mut bytes = named(name);
    bytes.extend(exposure.to_le_bytes());
    bytes.extend(532.0_f64.to_le_bytes());
    for row in 0..rows {
        bytes.extend((100.0 + f64::from(row)).to_le_bytes());
        bytes.extend((row * 3).to_le_bytes());
    }
    block(b"CURV", &bytes)
}

fn cube() -> Vec<u8> {
    let mut bytes = named("Map");
    for count in [2_u32, 3] {
        bytes.extend(count.to_le_bytes());
        bytes.extend(0.5_f64.to_le_bytes());
    }
    bytes.extend((0..6_u32).flat_map(u32::to_le_bytes));
    block(b"CUBE", &bytes)
}

fn file(blocks: &[Vec<u8>]) -> Vec<u8> {
    [b"MADE\x01\x00".to_vec(), blocks.concat()].concat()
}

fn all(found: &FoundOwned) -> Vec<u16> {
    (0..).take(found.parts.len()).collect()
}

fn made(file: &[u8], choose: impl Fn(&FoundOwned) -> Vec<u16>) -> Result<Read, Stopped> {
    let module = Module::default();
    let read = read(&module, file, choose);
    assert_eq!(module.running(), 0, "no job is left behind");
    read
}

/// Two curves, the second longer than one block, with a picture between them.
fn two_curves() -> Vec<u8> {
    file(&[curve("Sample 7", 10.0, 5), block(b"PICT", &[7; 40]), curve("Dark", 2.5, 2500)])
}

#[test]
fn two_tables_come_with_their_conditions_and_what_was_left_out() {
    let read = made(&two_curves(), all).expect("reads");
    let names: Vec<_> = read.found.parts.iter().map(|part| part.name.as_str()).collect();
    assert_eq!(names, ["Sample 7", "Dark"]);
    let conditions = &read.found.parts[1].conditions;
    let texts: Vec<_> = conditions.iter().map(|condition| (condition.name.as_str(), &condition.value)).collect();
    let number = |value, unit: &str| ConditionValueOwned::Number { value, unit: unit.to_owned() };
    assert_eq!(texts, [("Exposure", &number(2.5, "s")), ("Laser", &number(532.0, "nm"))]);

    let [left] = read.found.left_out.as_slice() else {
        panic!("one thing left out")
    };
    assert_eq!(left.text, "A block of the kind PICT, which this reader does not know.");
    // after the first bytes and the first curve
    let at = 6 + curve("Sample 7", 10.0, 5).len() as u64;
    assert_eq!(left.at, Some(Extent { at, len: 48 }));
    assert_eq!(read.rest, RestOwned::default());

    let of = |table| read.blocks.iter().filter(move |block| block.table == table);
    let [first] = of(0).collect::<Vec<_>>()[..] else {
        panic!("one block")
    };
    assert_eq!(first.columns[0], CellsOwned::numbers(vec![100.0, 101.0, 102.0, 103.0, 104.0]));
    assert_eq!(first.columns[1].values, ValuesOwned::U16(vec![0, 3, 6, 9, 12]), "a count stays one of 16 bits");
    assert_eq!(of(1).map(|block| block.columns[0].values.len()).collect::<Vec<_>>(), [1000, 1000, 500]);
}

#[test]
fn only_the_parts_that_are_wanted_are_read() {
    let file = two_curves();
    let looked = made(&file, |_| Vec::new()).expect("looks");
    assert_eq!((looked.found.parts.len(), looked.blocks.len()), (2, 0));
    assert!(looked.asked < 1000, "to look needs no rows: {} bytes", looked.asked);

    let one = made(&file, |_| vec![0]).expect("reads");
    assert_eq!(one.blocks.iter().map(|block| block.table).collect::<Vec<_>>(), [0]);
    assert_eq!(one.asked, looked.asked + 50);
}

#[test]
fn a_map_comes_as_a_grid() {
    let read = made(&file(&[cube()]), all).expect("reads");
    let PartShapeOwned::Grid { axes, .. } = &read.found.parts[0].shape else {
        panic!("a grid")
    };
    assert_eq!(axes[1].places, AxisPlacesOwned::Regular { first: 0.0, step: 0.5, count: 3 });
    assert_eq!(read.found.parts[0].rows(), Some(6));
    assert_eq!(read.blocks[0].columns[0].values, ValuesOwned::U32(vec![0, 1, 2, 3, 4, 5]));
}

#[test]
fn a_file_is_known_by_its_first_bytes() {
    let module = Module::default();
    let sure = |file: &[u8]| recognise(&module, file).expect("answers").guesses.first().map(|guess| guess.sure);
    assert_eq!(sure(&two_curves()), Some(Sure::Sure));
    assert_eq!(sure(b"MADE\x02\x00"), Some(Sure::No), "a newer version is told");
    assert_eq!(sure(b"PNG"), None);
    assert_eq!(sure(b""), None);
}

#[test]
fn a_damaged_file_is_refused_in_words() {
    let whole = file(&[curve("Sample 7", 10.0, 5)]);
    for len in 0..whole.len() {
        match made(&whole[..len], all) {
            Err(Stopped::Refused(JobErrorOwned::Unfit { reason, .. })) => assert_ne!(reason, "", "cut at {len}"),
            other => panic!("cut at {len}: {other:?}"),
        }
    }
}
