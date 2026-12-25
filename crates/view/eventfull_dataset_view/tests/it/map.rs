//! Maps of the efficiency over input voltage and load, and cuts through it.

use eventfull_dataset::{CellBox, GridSource, MemoryGrid, PlaceIndex, ReadPart, TableSource};
use eventfull_dataset_view::{Candidate, Family, HeldPlace, Map, MapSpec, Place, Scale, Shown, Size};

const SIZE: Size = Size { width: 480.0, height: 260.0 };

fn cell(grid: &MemoryGrid, volts: u32, load: u32) -> f64 {
    let one = CellBox::new(vec![volts..volts + 1, load..load + 1]);
    grid.cells(&one, ReadPart::First).expect("a cell")[0]
}

#[test]
fn uneven_places_have_cells_of_their_true_width() {
    let grid = MemoryGrid::efficiency();
    let map = Map::layout(&grid, &MapSpec::first(&grid).expect("a map"), SIZE).expect("laid out");
    let edges = &map.across.edges;
    assert_eq!((edges.len(), map.up.edges.len(), map.numbers.len()), (25, 14, 13 * 24));
    assert!((edges[0].abs() < 1e-9) && (edges[24] - 480.0).abs() < 1e-9);
    // 0.05 A to 0.25 A is 0.2 A, every other step 0.125 A
    let width = |cell: usize| edges[cell + 1] - edges[cell];
    assert!((width(0) / width(10) - 1.6).abs() < 1e-9, "{} and {}", width(0), width(10));
    assert_eq!(map.range.map(|r| r.hi < 100.0 && r.lo > 50.0), Some(true));
}

#[test]
fn a_place_names_its_cell_and_a_missing_one_says_so() {
    let grid = MemoryGrid::efficiency();
    let map = Map::layout(&grid, &MapSpec::first(&grid).expect("a map"), SIZE).expect("laid out");
    let low = map.at(Place { x: 1.0, y: 259.0 }).expect("the lower left cell");
    assert_eq!((low.across.0.get(), low.up.0.get(), low.value), (0, 0, Some(cell(&grid, 0, 0))));
    let high = map.at(Place { x: 479.0, y: 1.0 }).expect("the upper right cell");
    assert_eq!((high.across.0.get(), high.up.0.get(), high.value), (23, 12, None));
    assert_eq!(map.at(Place { x: 481.0, y: 1.0 }), None);
    // the second load is 0.25 A, though its cell reaches from 0.15 A to 0.3125 A
    let second = map.at(Place { x: map.across.edges[1] + 1.0, y: 259.0 }).expect("the second cell");
    assert_eq!((second.across.0.get(), second.across.1), (1, 0.25));
}

#[test]
fn axes_change_places() {
    let grid = MemoryGrid::efficiency();
    let spec = MapSpec {
        across: "input voltage".into(),
        up: "load current".into(),
        up_scale: Scale::Log,
        ..MapSpec::default()
    };
    let map = Map::layout(&grid, &spec, SIZE).expect("laid out");
    let at = map.at(Place { x: 479.0, y: 259.0 }).expect("20 V, the least load");
    assert_eq!((at.across.0.get(), at.up.0.get(), at.value), (12, 0, Some(cell(&grid, 12, 0))));
    let same = MapSpec { up: "input voltage".into(), ..spec };
    assert!(Map::layout(&grid, &same, SIZE).is_err());
}

#[test]
fn cuts_are_tables_of_one_family() {
    let grid = MemoryGrid::efficiency();
    let cut = |place| {
        let at = HeldPlace { axis: "input voltage".into(), place: PlaceIndex::new(place) };
        Map::cut(&grid, "load current", &[at], Shown::Value)
    };
    let (low, high) = (cut(0).expect("at 8 V"), cut(12).expect("at 20 V"));
    let page = high.rows(&high.columns().places(), high.all_rows()).expect("the cut");
    assert_eq!(page.columns()[1].1.numbers().map(|n| n[3]), Some(cell(&grid, 12, 3)));
    assert_eq!(high.facts(high.columns().find("efficiency").expect("the numbers")).expect("facts").missing.get(), 1);
    let candidates = [&high, &low].map(|t| Candidate { name: "cut", columns: t.columns(), conditions: t.conditions() });
    let families = Family::of(&candidates);
    assert_eq!((families[0].title().as_str(), families[0].members[0].legend.as_str()), ("by input voltage", "8 V"));
    assert!(cut(13).is_err());
}

#[test]
fn a_complex_cell_has_a_size_and_an_angle() {
    let grid = MemoryGrid::efficiency().complex(vec![0.0; 13 * 24]).expect("a part per cell");
    let cut = Map::cut(&grid, "load current", &[], Shown::Phase).expect("the phase");
    assert_eq!(
        cut.columns().iter().map(|c| c.title()).collect::<Vec<_>>(),
        ["load current (A)", "efficiency, phase (°)"]
    );
    assert!(Map::cut(&MemoryGrid::efficiency(), "load current", &[], Shown::Phase).is_err());
}
