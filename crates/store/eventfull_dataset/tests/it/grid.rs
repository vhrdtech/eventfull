//! The efficiency map of `MemoryGrid`, read by box.

use eventfull_dataset::{Axis, CellBox, GridSource, MemoryGrid, Parts, ReadPart};

#[test]
fn a_box_reads_its_cells_the_last_axis_fastest() {
    let map = MemoryGrid::efficiency();
    let all = map.cells(&CellBox::all(map.axes()), ReadPart::First).expect("the whole map");
    assert_eq!((all.len(), all.iter().filter(|v| v.is_nan()).count()), (13 * 24, 1));
    let part = map.cells(&CellBox::new(vec![2..4, 5..8]), ReadPart::First).expect("a box");
    let by_hand: Vec<f64> = [2, 3].iter().flat_map(|v| (5..8).map(move |l| v * 24 + l)).map(|at: usize| all[at]).collect();
    assert_eq!(part, by_hand);
}

#[test]
fn a_box_or_a_part_the_grid_lacks_is_refused() {
    let map = MemoryGrid::efficiency();
    for (cells, says) in [
        (CellBox::new(std::iter::once(0..13).collect()), "damaged: a box of 1 axes on a grid of 2"),
        (CellBox::new(vec![0..14, 0..24]), "axis \"input voltage\": it has no such places"),
        (CellBox::new(vec![0..13, 5..5]), "axis \"load current\": it has no such places"),
    ] {
        assert_eq!(map.cells(&cells, ReadPart::First).expect_err("no such box").to_string(), says);
    }
    let one = CellBox::new(vec![0..1, 0..1]);
    assert!(map.cells(&one, ReadPart::Imaginary).is_err());
    let twisted = map.complex(vec![0.5; 13 * 24]).expect("a part per cell");
    assert_eq!((twisted.parts(), twisted.cells(&one, ReadPart::Imaginary)), (Parts::Complex, Ok(vec![0.5])));
}

#[test]
fn an_axis_has_places_that_rise_or_fall() {
    assert!(Axis::listed("load", "A", &[3.0, 1.0, 0.5]).is_ok());
    for places in [&[][..], &[1.0, 1.0], &[1.0, 3.0, 2.0], &[1.0, f64::NAN]] {
        assert!(Axis::listed("load", "A", places).is_err(), "{places:?}");
    }
    assert!(Axis::regular("load", "A", 0.0, 0.0, 5).is_err());
    assert!(Axis::regular("load", "A", 0.0, 1.0, 0).is_err());
}
