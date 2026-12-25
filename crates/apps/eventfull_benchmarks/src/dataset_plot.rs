//! Plots and maps of a dataset without time (DATA-3, DATA-4), timed: the reads a job does and the layout a frame does.
//!
//! - plot: a table of a million rows in memory, one curve over a column that rises, over one that goes up and down, and
//!   over one in no order; the whole at 1600 points, a zoom to a hundredth and to a tenth, then the layout.
//! - map: a grid of 4096 by 4096 cells on 1600 by 900 points, the colours by the ends and by quantiles, a zoom to a
//!   hundredth of each axis, then the layout.

use std::hint::black_box;

use eventfull_dataset::{
    Axis, CellBox, Column, Columns, Conditions, DatasetError, GridSource, HeldTable, Parts, Quantity, ReadPart, Role, TableSource, Unit,
    Values,
};
use eventfull_dataset_view::{ColourFit, Fraction, Map, MapData, MapSpec, Plot, PlotData, PlotSpec, Size, Table, ValueRange, ViewError};

use crate::data::Rng;
use crate::timing::{ms, time};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Rows of the table.
const ROWS: usize = 1_000_000;
/// Cells along each axis of the grid.
const SIDE: u32 = 4096;
/// The drawing.
const SIZE: Size = Size { width: 1600.0, height: 900.0 };

/// A grid held row by row, so a read costs its copy alone.
struct HeldGrid {
    axes: Vec<Axis>,
    quantity: Quantity,
    conditions: Conditions,
    cells: Vec<f64>,
}

impl GridSource for HeldGrid {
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
        let along = |axis| cells.at(axis).map_or(0..0, |r| r.start.get() as usize..r.end.get() as usize);
        let (rows, columns) = (along(0), along(1));
        let mut read = Vec::with_capacity(rows.len() * columns.len());
        for row in rows {
            let line = row * SIDE as usize;
            read.extend_from_slice(&self.cells[line + columns.start..line + columns.end]);
        }
        Ok(read)
    }
}

/// Times `f` and prints its median and slowest.
fn case<T>(name: &str, mut f: impl FnMut() -> Result<T, ViewError>) -> Res<()> {
    let mut failed = Ok(());
    let (median, slowest) = time(|| {
        if let Err(e) = black_box(f()) {
            failed = Err(e.into());
        }
    });
    println!("  {name:<34} {:>8.2} / {:>8.2}", ms(median), ms(slowest));
    failed
}

fn plots() -> Res<()> {
    let mut rng = Rng::new(7);
    let mut noise = || (rng.next_u64() >> 40) as f64;
    let y: Vec<f64> = (0..ROWS).map(|_| noise()).collect();
    let half = ROWS / 2;
    let orders: [(&str, Vec<f64>); 3] = [
        ("rising", (0..ROWS).map(|row| row as f64).collect()),
        ("up and down", (0..ROWS).map(|row| 2.0 * row.min(2 * half - row) as f64).collect()),
        ("in no order", (0..ROWS).map(|_| noise() * ROWS as f64 / (1u64 << 24) as f64).collect()),
    ];
    for (order, x) in orders {
        println!("plot, {ROWS} rows, x {order}");
        let columns = vec![Column::number("x", "A").role(Role::Independent), Column::number("y", "V")];
        let cells = vec![Values::Numbers(x), Values::Numbers(y.clone())];
        let table = HeldTable::new(Columns::new(columns)?, Conditions::default(), cells)?;
        let tables = [Table { name: "own", source: &table }];
        let spec = PlotSpec::first(table.columns())?;
        let width = SIZE.width as u32;
        let whole = PlotData::read(&tables, &spec, width)?;
        case("read whole", || PlotData::read(&tables, &spec, width))?;
        for (name, share) in [("read a hundredth", 0.01), ("read a tenth", 0.1)] {
            let range = ValueRange { lo: 0.4 * ROWS as f64, hi: (0.4 + share) * ROWS as f64 };
            case(name, || whole.zoomed(&tables, &spec, range, width))?;
        }
        case("lay out the whole", || Plot::layout(&whole, &spec, SIZE))?;
    }
    Ok(())
}

fn maps() -> Res<()> {
    println!("map, {SIDE} x {SIDE} cells");
    let mut rng = Rng::new(9);
    let grid = HeldGrid {
        axes: vec![
            Axis::regular("delay", "s", 0.0, 1.0, SIDE)?,
            Axis::regular("time", "s", 0.0, 1.0, SIDE)?,
        ],
        quantity: Quantity { name: "level".to_owned(), unit: Unit::from("V") },
        conditions: Conditions::default(),
        cells: (0..SIDE as usize * SIDE as usize).map(|_| (rng.next_u64() >> 40) as f64).collect(),
    };
    let spec = MapSpec::first(&grid)?;
    let (low, high) = Fraction::new(0.02).zip(Fraction::new(0.98)).ok_or("two shares")?;
    let ranked = MapSpec { fit: ColourFit::Quantiles { low, high }, ..spec.clone() };
    let part = ValueRange::new(1000.0, 1000.0 + f64::from(SIDE) / 100.0);
    let zoom = MapSpec { across_range: part, up_range: part, ..spec.clone() };
    for (name, spec) in [
        ("read whole", &spec),
        ("read whole, colours by quantiles", &ranked),
        ("read a hundredth of each axis", &zoom),
    ] {
        case(name, || MapData::read(&grid, spec, SIZE))?;
    }
    let whole = MapData::read(&grid, &spec, SIZE)?;
    case("lay out the whole", || Map::placed(&whole, &spec, SIZE))
}

/// Times the reads and layouts and prints a line per case.
pub fn run() -> Res<()> {
    println!("== datasets at {} x {} points, median / slowest (ms)", SIZE.width, SIZE.height);
    plots()?;
    maps()
}
