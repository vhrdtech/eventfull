//! Requests and answers that are wrong, each in one way.

use eventfull_module_api::GroupValueOwned;
use eventfull_reader_api::{
    AXES_MAX, AxisOwned, AxisPlacesOwned, Extent, FileHeadOwned, FileInfoOwned, FoundOwned, HEAD_BYTES_MAX, LEFT_OUT_MAX, LeftOutOwned,
    PLACES_MAX, PartOwned, PartShapeOwned, QuantityOwned, ReadBreach, RequestOwned,
};
use eventfull_table_api::{Breach, ColumnOwned, KindOwned, NoteLevel, NoteOwned, Place, ROWS_MAX, Role, Stored, What};

use crate::module::info;

fn file(name: &str, size: u64) -> FileInfoOwned {
    FileInfoOwned { name: name.to_owned(), size }
}

#[test]
fn a_module_never_learns_where_a_file_is() {
    for path in ["/home/a/b.made", "..\\b.made", "", "a\0b"] {
        assert_eq!(file(path, 1).check(), Err(ReadBreach::FileName), "{path:?}");
    }
    assert_eq!(file("Probe 7 (dunkel).made", 1).check(), Ok(()));
}

#[test]
fn a_head_has_all_the_first_bytes() {
    let head = |size, len| FileHeadOwned { file: file("a", size), head: vec![0; len] }.check();
    assert_eq!(head(10, 10), Ok(()));
    assert_eq!(head(10, 9), Err(ReadBreach::Given { given: 9, asked: 10 }));
    assert_eq!(head(1 << 40, HEAD_BYTES_MAX), Ok(()));
    let all = HEAD_BYTES_MAX as u64;
    assert_eq!(head(1 << 40, HEAD_BYTES_MAX + 1), Err(ReadBreach::Given { given: all + 1, asked: all }));
}

#[test]
fn a_request_has_every_settings_group_once() {
    let settings = |groups: &[&str]| {
        let settings = groups.iter().map(|group| GroupValueOwned { group: (*group).to_owned(), value: vec![] }).collect();
        let mut info = info();
        info.settings = vec!["a.b".to_owned(), "a.c".to_owned()];
        RequestOwned { reader: "made".to_owned(), file: file("a", 1), settings }.check(&info)
    };
    assert_eq!(settings(&["a.c", "a.b"]), Ok(()));
    assert_eq!(settings(&["a.b"]), Err(Breach::Unfit(What::Setting).into()));
    assert_eq!(settings(&["a.b", "a.b"]), Err(Breach::NoPlace(What::Setting).into()));
}

/// A table with one column of numbers.
pub fn table(name: &str, rows: Option<u64>) -> PartOwned {
    let column = ColumnOwned {
        name: "counts".to_owned(),
        unit: String::new(),
        role: Role::Measured,
        kind: KindOwned::Number { stored: Stored::F64 },
    };
    let shape = PartShapeOwned::Table { columns: vec![column], rows };
    PartOwned { name: name.to_owned(), conditions: Vec::new(), shape }
}

fn axis(name: &str, places: AxisPlacesOwned) -> AxisOwned {
    AxisOwned { name: name.to_owned(), unit: "um".to_owned(), places }
}

fn grid(axes: Vec<AxisOwned>, complex: bool) -> PartOwned {
    let cells = QuantityOwned {
        name: "counts".to_owned(),
        unit: String::new(),
        stored: Stored::F32,
        complex,
    };
    PartOwned {
        name: "Map".to_owned(),
        conditions: Vec::new(),
        shape: PartShapeOwned::Grid { axes, cells },
    }
}

fn found(parts: Vec<PartOwned>) -> FoundOwned {
    FoundOwned { parts, ..FoundOwned::default() }
}

fn axes(places: Vec<AxisPlacesOwned>) -> Result<(), Breach> {
    found(vec![grid(
        places.into_iter().enumerate().map(|(n, places)| axis(&format!("a{n}"), places)).collect(),
        false,
    )])
    .check(100)
}

#[test]
fn axes_rise_or_fall_and_are_bounded() {
    let regular = |first, step, count| AxisPlacesOwned::Regular { first, step, count };
    let number = Err(Breach::Number(What::Axis));
    assert_eq!(axes(vec![regular(1.0, -0.5, 3), AxisPlacesOwned::Listed(vec![3.0, 2.0, 0.5])]), Ok(()));
    assert_eq!(axes(vec![]), Err(Breach::TooFew(What::Axis)));
    assert_eq!(axes(vec![regular(0.0, 1.0, 0)]), Err(Breach::TooFew(What::Axis)));
    assert_eq!(axes(vec![regular(0.0, 0.0, 3)]), number);
    assert_eq!(axes(vec![regular(f64::MAX, f64::MAX, 3)]), number);
    assert_eq!(axes(vec![AxisPlacesOwned::Listed(vec![1.0, 1.0])]), number);
    assert_eq!(axes(vec![AxisPlacesOwned::Listed(vec![1.0, f64::NAN])]), number);
    assert_eq!(axes(vec![AxisPlacesOwned::Unknown(5)]), Err(Breach::Newer(What::Axis)));

    let (has, max) = (AXES_MAX as u64 + 1, AXES_MAX as u64);
    assert_eq!(axes(vec![regular(0.0, 1.0, 1); AXES_MAX + 1]), Err(Breach::TooMany { what: What::Axis, has, max }));
    let half: Vec<f64> = (0..=PLACES_MAX / 2).map(|n| n as f64).collect();
    let max = PLACES_MAX as u64;
    let too_many = Err(Breach::TooMany { what: What::Axis, has: max + 2, max });
    assert_eq!(axes(vec![AxisPlacesOwned::Listed(half); 2]), too_many, "all lists count together");
    let cells = axes(vec![regular(0.0, 1.0, 1 << 20); 4]);
    assert_eq!(cells, Err(Breach::TooMany { what: What::Row, has: u64::MAX, max: ROWS_MAX }), "no overflow");
}

#[test]
fn a_complex_grid_has_two_columns() {
    let places = AxisPlacesOwned::Regular { first: 0.0, step: 1.0, count: 4 };
    let mut part = grid(vec![axis("x", places)], true);
    assert_eq!(part.columns().len(), 2);
    assert_eq!(found(vec![part.clone()]).check(0), Ok(()));
    if let PartShapeOwned::Grid { cells, .. } = &mut part.shape {
        cells.name = "imaginary part".to_owned();
    }
    assert_eq!(found(vec![part]).check(0), Ok(()), "whatever its name is");
}

#[test]
fn what_is_told_lies_in_the_file() {
    let places = AxisPlacesOwned::Regular { first: 0.0, step: 1.0, count: 4 };
    let told = |change: &dyn Fn(&mut FoundOwned)| {
        let mut found = found(vec![grid(vec![axis("x", places.clone())], false)]);
        change(&mut found);
        found.check(100)
    };
    let left_out = |at, len| LeftOutOwned { text: "A picture.".to_owned(), at: Some(Extent { at, len }) };
    assert_eq!(told(&|f| f.left_out.push(left_out(90, 10))), Ok(()));
    assert_eq!(told(&|f| f.left_out.push(left_out(90, 11))), Err(Breach::NoPlace(What::LeftOut)));
    assert_eq!(told(&|f| f.left_out.push(left_out(u64::MAX, 1))), Err(Breach::NoPlace(What::LeftOut)));
    let (has, max) = (LEFT_OUT_MAX as u64 + 1, LEFT_OUT_MAX as u64);
    let too_many = Err(Breach::TooMany { what: What::LeftOut, has, max });
    assert_eq!(told(&|f| f.left_out = vec![left_out(0, 1); LEFT_OUT_MAX + 1]), too_many);
    let note = |place| NoteOwned { level: NoteLevel::Told, place, text: "It was cut.".to_owned() };
    assert_eq!(told(&|f| f.notes.push(note(Place::Table(0)))), Ok(()));
    assert_eq!(told(&|f| f.notes.push(note(Place::Table(1)))), Err(Breach::NoPlace(What::Note)));
    assert_eq!(told(&|f| f.notes.push(note(Place::Band(0)))), Err(Breach::NoPlace(What::Note)));
    assert_eq!(told(&|f| f.parts.clear()), Err(Breach::TooFew(What::Table)));
}
