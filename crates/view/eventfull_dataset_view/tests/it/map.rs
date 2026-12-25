//! Maps of the efficiency over input voltage and load, and cuts through it.

use std::sync::atomic::{AtomicU64, Ordering};

use eventfull_dataset::{
    Axis, CellBox, CellCount, Conditions, DatasetError, GridSource, MemoryGrid, Parts, PlaceIndex, Quantity, ReadPart, TableSource, Unit,
};
use eventfull_dataset_view::{
    BlockShown, Candidate, ColourFit, Family, Fraction, HeldPlace, Map, MapData, MapSpec, Place, Scale, Shown, Size, ValueRange, ViewError,
};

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
    assert_eq!((edges.len(), map.up.edges.len(), map.numbers().len()), (25, 14, 13 * 24));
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
    assert_eq!((low.across.low.get(), low.up.low.get(), low.value), (0, 0, Some(cell(&grid, 0, 0))));
    let high = map.at(Place { x: 479.0, y: 1.0 }).expect("the upper right cell");
    assert_eq!((high.across.low.get(), high.up.low.get(), high.value), (23, 12, None));
    assert_eq!(map.at(Place { x: 481.0, y: 1.0 }), None);
    // the second load is 0.25 A, though its cell reaches from 0.15 A to 0.3125 A
    let second = map.at(Place { x: map.across.edges[1] + 1.0, y: 259.0 }).expect("the second cell");
    assert_eq!((second.across.low.get(), second.across.values), (1, (0.25, 0.25)));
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
    assert_eq!((at.across.low.get(), at.up.low.get(), at.value), (12, 0, Some(cell(&grid, 12, 0))));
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

/// A grid whose cells are computed, of any size, which counts those it gave.
struct Computed {
    axes: Vec<Axis>,
    quantity: Quantity,
    conditions: Conditions,
    of: fn(u32, u32) -> f64,
    read: AtomicU64,
}

impl Computed {
    fn new(axes: [Axis; 2], of: fn(u32, u32) -> f64) -> Self {
        Self {
            axes: axes.into(),
            quantity: Quantity { name: "level".into(), unit: Unit::from("V") },
            conditions: Conditions::default(),
            of,
            read: AtomicU64::new(0),
        }
    }

    fn cells_read(&self) -> CellCount {
        CellCount::new(self.read.swap(0, Ordering::Relaxed))
    }
}

impl GridSource for Computed {
    fn axes(&self) -> &[Axis] {
        &self.axes
    }

    fn quantity(&self) -> &Quantity {
        &self.quantity
    }

    fn parts(&self) -> Parts {
        Parts::One
    }

    fn conditions(&self) -> &Conditions {
        &self.conditions
    }

    fn cells(&self, cells: &CellBox, _: ReadPart) -> Result<Vec<f64>, DatasetError> {
        cells.check(&self.axes)?;
        self.read.fetch_add(cells.count().get(), Ordering::Relaxed);
        let along = |axis| cells.at(axis).map_or(0..0, |r| r.start.get()..r.end.get());
        Ok(along(0).flat_map(|a| along(1).map(move |b| (self.of)(a, b))).collect())
    }
}

fn even(name: &str, count: u32) -> Axis {
    Axis::regular(name, "s", 0.0, 1.0, count).expect("an even axis")
}

/// Even places, then as many ten times as far apart, falling.
fn uneven(name: &str, count: u32) -> Axis {
    let places: Vec<f64> = (0..count).rev().map(|i| f64::from(i) + 9.0 * f64::from(i.saturating_sub(count / 2))).collect();
    Axis::listed(name, "s", &places).expect("a falling axis")
}

/// No two cells alike, with a peak, a dip, a gap and an infinite cell.
fn rough(a: u32, b: u32) -> f64 {
    match (a, b) {
        (301, 777) => 1e6,
        (302, 1503) => -1e6,
        (5, 5) => f64::INFINITY,
        (100..108, 40..60) => f64::NAN,
        _ => f64::from((a.wrapping_mul(2_654_435_761) ^ b.wrapping_mul(1_597_334_677)) >> 16),
    }
}

#[test]
fn a_grid_of_more_cells_than_points_keeps_the_ends_of_each_block() {
    let grid = Computed::new([uneven("delay", 700), even("time", 2_000)], rough);
    let size = Size { width: 300.0, height: 200.0 };
    let map = Map::layout(&grid, &MapSpec::first(&grid).expect("a map"), size).expect("laid out");
    assert_eq!(grid.cells_read().get(), 700 * 2_000);
    let (columns, rows) = (&map.across.cells, &map.up.cells);
    assert!(
        (300..=600).contains(&columns.len()) && (200..=400).contains(&rows.len()),
        "{} by {}",
        columns.len(),
        rows.len()
    );
    assert_eq!(
        (columns.iter().map(|c| c.count()).sum::<u32>(), rows.iter().map(|c| c.count()).sum::<u32>()),
        (2_000, 700)
    );
    let mut seen = 0;
    for (row, up) in rows.iter().enumerate() {
        for (column, across) in columns.iter().enumerate() {
            // the upwards axis falls: its lowest value is at its last place
            let cells = (up.high.get()..=up.low.get()).flat_map(|a| (across.low.get()..=across.high.get()).map(move |b| rough(a, b)));
            let finite: Vec<f64> = cells.filter(|v| v.is_finite()).collect();
            seen += finite.len() as u64;
            let ends = finite.iter().copied().reduce(f64::min).zip(finite.iter().copied().reduce(f64::max));
            let at = row * columns.len() + column;
            let (least, greatest) = (map.least[at], map.greatest[at]);
            assert_eq!(Some((least, greatest)).filter(|(v, _)| v.is_finite()), ends, "block {column}, {row}");
        }
    }
    assert_eq!((map.missing.get(), map.infinite.get(), seen), (160, 1, 700 * 2_000 - 161));
    assert_eq!(map.range, ValueRange::new(-1e6, 1e6));
    // the peak colours its block, or the dip does
    assert!(map.numbers().contains(&1e6) && !map.numbers().contains(&-1e6));
    let dips = MapSpec {
        block: BlockShown::Least,
        ..MapSpec::first(&grid).expect("a map")
    };
    let dips = Map::layout(&grid, &dips, size).expect("laid out");
    assert!(dips.numbers().contains(&-1e6) && !dips.numbers().contains(&1e6));
}

#[test]
fn blocks_of_an_uneven_axis_have_their_true_width() {
    let grid = Computed::new([even("row", 2), uneven("delay", 1_000)], |_, b| f64::from(b));
    let size = Size { width: 400.0, height: 20.0 };
    let map = Map::layout(&grid, &MapSpec::first(&grid).expect("a map"), size).expect("laid out");
    // 500 places a second apart, 500 ten seconds apart: 5 490 s between the outer places and half a cell beyond each
    let point = 400.0 / 5_495.5;
    let (edges, cells) = (&map.across.edges, &map.across.cells);
    assert_eq!((edges[0], edges.last().copied()), (0.0, Some(400.0)));
    for (two, cell) in edges.windows(2).zip(cells) {
        let width = two[1] - two[0];
        assert!(width <= 1.0 || cell.count() == 1, "{} cells {width} points wide", cell.count());
        // in the even stretches each place of a block is as wide as its neighbours
        let each = if cell.values.1 < 499.0 { point } else { 10.0 * point };
        if !(499.0..=510.0).contains(&cell.values.0) && !(499.0..=510.0).contains(&cell.values.1) {
            assert!((width - each * f64::from(cell.count())).abs() < 1e-9, "{cell:?} is {width} points wide");
        }
    }
    let under = map.at(Place { x: 0.5, y: 1.0 }).expect("the first block");
    assert_eq!(
        (under.across.low.get(), under.across.values.0, under.count().get()),
        (999, 0.0, u64::from(under.across.count()))
    );
    assert_eq!(under.ends, Some((f64::from(under.across.high.get()), 999.0)));
}

#[test]
fn a_zoom_reads_the_cells_of_its_range_alone() {
    // 2^40 cells, of which no read could give all
    let grid = Computed::new([even("delay", 1 << 20), even("time", 1 << 20)], |a, b| f64::from(a) + f64::from(b));
    let first = MapSpec::first(&grid).expect("a map");
    let refused = MapData::read(&grid, &first, SIZE).expect_err("too many cells");
    assert_eq!(refused.to_string(), "1099511627776 cells to show, 67108864 at most: show a part of the grid");
    let zoom = MapSpec {
        across_range: ValueRange::new(1_000.0, 1_010.0),
        up_range: ValueRange::new(5_000.2, 5_001.2),
        ..first
    };
    let data = MapData::read(&grid, &zoom, SIZE).expect("a part");
    assert_eq!(grid.cells_read().get(), 11 * 2);
    let map = Map::placed(&data, &zoom, SIZE).expect("laid out");
    assert_eq!(
        map.across.cells.iter().map(|c| c.low.get()).collect::<Vec<_>>(),
        (1_000..=1_010).collect::<Vec<_>>()
    );
    // the outer cells are cut at the ends of the axis
    assert_eq!((map.across.edges[0], map.across.edges[1], map.across.edges[11]), (0.0, 24.0, 480.0));
    assert_eq!(map.at(Place { x: 30.0, y: 259.0 }).and_then(|c| c.value), Some(1_001.0 + 5_000.0));
    // laid out again without a read, further in; nothing was read past the first range
    let further = MapSpec { across_range: ValueRange::new(1_009.0, 1_013.0), ..zoom.clone() };
    let map = Map::placed(&data, &further, SIZE).expect("laid out again");
    assert_eq!(map.at(Place { x: 10.0, y: 1.0 }).map(|c| c.across.low.get()), Some(1_009));
    assert_eq!((map.at(Place { x: 400.0, y: 1.0 }), grid.cells_read().get()), (None, 0));
    let other = MapSpec { up_scale: Scale::Log, ..zoom.clone() };
    assert_eq!(Map::placed(&data, &other, SIZE), Err(ViewError::Value("the map was read for other cells")));
    // beside the grid there is nothing to see
    let beside = MapSpec { across_range: ValueRange::new(-9.0, -5.0), ..zoom.clone() };
    let map = Map::layout(&grid, &beside, SIZE).expect("an empty map");
    assert_eq!((map.across.cells.len(), map.range, grid.cells_read().get()), (0, None, 0));
    let backwards = MapSpec { across_range: Some(ValueRange { lo: 5.0, hi: 4.0 }), ..zoom };
    assert!(matches!(MapData::read(&grid, &backwards, SIZE), Err(ViewError::Value(_))));
}

#[test]
fn colours_leave_out_the_shares_the_caller_names() {
    // 0 to 100 in some order, with an outlier in place of 100, a missing and an infinite cell beside them
    let grid = Computed::new([even("row", 1), even("time", 103)], |_, b| match b {
        101 => f64::NAN,
        102 => f64::NEG_INFINITY,
        b => match f64::from(b * 37 % 101) {
            100.0 => 1e9,
            v => v,
        },
    });
    let share = |q| Fraction::new(q).expect("a share");
    let range = |low, high, width| {
        let fit = ColourFit::Quantiles { low: share(low), high: share(high) };
        let spec = MapSpec { fit, ..MapSpec::first(&grid).expect("a map") };
        Map::layout(&grid, &spec, Size { width, height: 20.0 }).map(|map| map.range)
    };
    // on 480 points, and in blocks on 7: every cell counts once
    for width in [480.0, 7.0] {
        assert_eq!(range(0.02, 0.98, width), Ok(ValueRange::new(2.0, 98.0)));
        // a quarter of the way from the 10th number to the next
        assert_eq!(range(0.1025, 0.5, width), Ok(ValueRange::new(10.25, 50.0)));
        assert_eq!(range(0.0, 1.0, width), Ok(ValueRange::new(0.0, 1e9)));
    }
    assert!(matches!(range(0.5, 0.5, 480.0), Err(ViewError::Value(_))));
    let all = Map::layout(&grid, &MapSpec::first(&grid).expect("a map"), SIZE).expect("laid out");
    assert_eq!((all.range, all.missing.get(), all.infinite.get()), (ValueRange::new(0.0, 1e9), 1, 1));
    // a map read with set colours has no quantiles to go back to
    let fit = ColourFit::Quantiles { low: share(0.1), high: share(0.9) };
    let set = MapSpec {
        fit,
        range: ValueRange::new(0.0, 1.0),
        ..MapSpec::first(&grid).expect("a map")
    };
    let data = MapData::read(&grid, &set, SIZE).expect("read");
    assert_eq!(Map::placed(&data, &set, SIZE).map(|map| map.range), Ok(ValueRange::new(0.0, 1.0)));
    assert!(Map::placed(&data, &MapSpec { range: None, ..set }, SIZE).is_err());
    // quantiles of more cells than are held at once
    let large = Computed::new([even("row", 5_000), even("time", 5_000)], |_, _| 0.0);
    let spec = MapSpec { fit, ..MapSpec::first(&large).expect("a map") };
    let refused = MapData::read(&large, &spec, SIZE).expect_err("too many to rank");
    assert_eq!(
        refused.to_string(),
        "25000000 cells to find their quantiles, 16777216 at most: show a part of the grid"
    );
}
