//! A table and a grid made up in memory, for the tests of what reads one (feature `fakes`).

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    Axis, Cell, CellBox, CellCount, Column, ColumnIndex, Columns, Condition, Conditions, DatasetError, GridSource, HeldTable, Page, Parts,
    Quantity, ReadPart, Role, RowCount, RowIndex, TableSource, TableState, Unit, Values,
};

/// Rows of [MemoryTable::sweep].
const SWEEP_ROWS: u32 = 401;
/// The frequency of its first row.
const SWEEP_FROM: exact_units::Hz<u32> = exact_units::Hz::new(100);
/// How many decades it spans, to 1 MHz.
const SWEEP_DECADES: f64 = 4.0;
/// The corner of its filter, 8 kHz.
const CORNER: exact_units::Hz<u32> = exact_units::Hz::new(8_000);
/// The quality factor of its filter: a peak of 6 dB at the corner.
const SWEEP_Q: f64 = 2.0;
/// The missing cells of the sweep, by column and row.
const SWEEP_MISSING: [(usize, u32); 3] = [(1, 40), (2, 40), (3, 400)];

/// A table in memory that a test makes, grows and breaks. It stands in for a stored one: the same trait, the same
/// answers.
///
/// ```
/// use eventfull_dataset::{Cell, Column, Columns, MemoryTable, RowIndex, TableSource, TableState};
///
/// let columns = Columns::new(vec![Column::label("board"), Column::number("ripple", "mV")]).unwrap();
/// let mut table = MemoryTable::growing(columns).unwrap();
/// table.push(&[Cell::Text("B1"), Cell::Number(11.4)]).unwrap();
/// table.push(&[Cell::Text("B2"), Cell::Missing]).unwrap();
/// assert_eq!((table.row_count().get(), table.state()), (2, TableState::Growing));
/// table.end(TableState::Finished);
/// table.break_at(RowIndex::new(1));
/// assert!(table.rows(&table.columns().places(), table.all_rows()).is_err());
/// ```
#[derive(Debug)]
pub struct MemoryTable {
    held: HeldTable,
    state: TableState,
    /// The row no read gets past
    broken: Option<RowIndex>,
    /// Cells given by [TableSource::rows]
    read: AtomicU64,
}

impl MemoryTable {
    /// A finished table with the rows of `held`.
    pub fn new(held: HeldTable) -> Self {
        Self {
            held,
            state: TableState::Finished,
            broken: None,
            read: AtomicU64::new(0),
        }
    }

    /// A table of `columns` without a row yet, still written.
    pub fn growing(columns: Columns) -> Result<Self, DatasetError> {
        let cells = columns.iter().map(|c| Values::of(&c.kind)).collect();
        Ok(Self {
            state: TableState::Growing,
            ..Self::new(HeldTable::new(columns, Conditions::default(), cells)?)
        })
    }

    /// The sweep every test can take: a second-order low-pass over frequency, 401 rows from 100 Hz to 1 MHz, a hundred
    /// to a decade.
    ///
    /// Its columns: `frequency` (Hz, set), `gain` (dB), `phase` (°), `coherence`. Three cells are missing: the gain and
    /// the phase of row 40, the coherence of row 400. The gain peaks at 6 dB near row 190. Its conditions: board B3,
    /// 25 °C.
    ///
    /// # Panics
    ///
    /// Never: its columns and cells are fixed.
    pub fn sweep() -> Self {
        let mut cells = vec![Vec::new(); 4];
        for row in 0..SWEEP_ROWS {
            let decades = SWEEP_DECADES * f64::from(row) / f64::from(SWEEP_ROWS - 1);
            let frequency = f64::from(SWEEP_FROM.value) * libm::exp10(decades);
            let u = frequency / f64::from(CORNER.value);
            let (re, im) = (1.0 - u * u, u / SWEEP_Q);
            let gain = -20.0 * libm::log10(libm::hypot(re, im));
            let phase = -libm::atan2(im, re).to_degrees();
            let coherence = 1.0 - 0.02 * f64::from(row) / f64::from(SWEEP_ROWS);
            for (cells, v) in cells.iter_mut().zip([frequency, gain, phase, coherence]) {
                cells.push(v);
            }
        }
        for (column, row) in SWEEP_MISSING {
            if let Some(cell) = cells.get_mut(column).and_then(|c| c.get_mut(row as usize)) {
                *cell = f64::NAN;
            }
        }
        let columns = vec![
            Column::number("frequency", "Hz").role(Role::Independent),
            Column::number("gain", "dB"),
            Column::number("phase", "°"),
            Column::number("coherence", ""),
        ];
        let conditions = vec![Condition::text("board", "B3"), Condition::number("temperature", 25.0, "°C")];
        Self::new(made(columns, conditions, cells.into_iter().map(Values::Numbers).collect()))
    }

    /// A load sweep at `temperature` in °C, one of a family: 24 rows of `load current` (A, set), `output voltage` (V),
    /// `loss` (W) and `efficiency` (%). A hotter one loses more. Its conditions: board B3, the temperature.
    ///
    /// # Panics
    ///
    /// Never, for a finite temperature.
    pub fn load_sweep(temperature: f64) -> Self {
        let hot = 1.0 + (temperature - 25.0) / 500.0;
        let mut cells = vec![Vec::new(); 4];
        for row in 0..24 {
            let load = if row == 0 { 0.05 } else { 0.125 * f64::from(row + 1) };
            let output = 5.004 - 0.0031 * load;
            let loss = hot * (0.058 + 0.038 * load + 0.031 * load * load);
            let efficiency = 100.0 * output * load / (output * load + loss);
            for (cells, v) in cells.iter_mut().zip([load, output, loss, efficiency]) {
                cells.push(v);
            }
        }
        let columns = vec![
            Column::number("load current", "A").role(Role::Independent),
            Column::number("output voltage", "V"),
            Column::number("loss", "W"),
            Column::number("efficiency", "%"),
        ];
        let conditions = vec![Condition::text("board", "B3"), Condition::number("temperature", temperature, "°C")];
        Self::new(made(columns, conditions, cells.into_iter().map(Values::Numbers).collect()))
    }

    /// Adds a row, a cell per column. Refused, and nothing added: another number of cells, a cell of another kind than
    /// its column.
    pub fn push(&mut self, row: &[Cell<'_>]) -> Result<(), DatasetError> {
        let columns = self.held.columns().clone();
        if row.len() != columns.len() {
            return Err(DatasetError::Damaged(format!(
                "a row of {} cells in a table of {} columns",
                row.len(),
                columns.len()
            )));
        }
        let mut grown = Vec::with_capacity(columns.len());
        for ((at, column), cell) in columns.places().into_iter().zip(&columns).zip(row) {
            let mut values = self.held.cells(at)?.clone();
            if !values.push(*cell) {
                return Err(DatasetError::Kind {
                    column: column.name.clone(),
                    holds: column.kind.holds(),
                    asked: cell.holds(),
                });
            }
            grown.push(values);
        }
        self.held = HeldTable::new(columns, self.held.conditions().clone(), grown)?;
        Ok(())
    }

    /// Says how the writing ended, or that it goes on.
    pub fn end(&mut self, state: TableState) {
        self.state = state;
    }

    /// From now on a read that takes in `row` fails as a damaged file does.
    pub fn break_at(&mut self, row: RowIndex) {
        self.broken = Some(row);
    }

    /// The cells read so far: what a test holds a reader's thrift to.
    pub fn cells_read(&self) -> CellCount {
        CellCount::new(self.read.load(Ordering::Relaxed))
    }
}

impl TableSource for MemoryTable {
    fn columns(&self) -> &Columns {
        self.held.columns()
    }

    fn conditions(&self) -> &Conditions {
        self.held.conditions()
    }

    fn row_count(&self) -> RowCount {
        self.held.row_count()
    }

    fn state(&self) -> TableState {
        self.state
    }

    fn rows(&self, columns: &[ColumnIndex], rows: Range<RowIndex>) -> Result<Page, DatasetError> {
        let page = self.held.rows(columns, rows)?;
        if let Some(broken) = self.broken.filter(|row| page.rows().binary_search(row).is_ok()) {
            return Err(DatasetError::Damaged(format!("row {} can't be read", broken.get())));
        }
        self.read.fetch_add((page.len() * columns.len()) as u64, Ordering::Relaxed);
        Ok(page)
    }
}

/// A grid in memory that a test makes.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryGrid {
    axes: Vec<Axis>,
    quantity: Quantity,
    conditions: Conditions,
    /// The first number of each cell, the last axis fastest
    first: Vec<f64>,
    /// The imaginary parts, of a complex grid
    imaginary: Option<Vec<f64>>,
}

impl MemoryGrid {
    /// A grid of `axes` with a number per cell, the last axis fastest, NaN where one is missing.
    pub fn new(axes: Vec<Axis>, quantity: Quantity, conditions: Conditions, cells: Vec<f64>) -> Result<Self, DatasetError> {
        let grid = Self { axes, quantity, conditions, first: cells, imaginary: None };
        grid.check(grid.first.len())?;
        Ok(grid)
    }

    /// The same grid with an imaginary part per cell.
    pub fn complex(self, imaginary: Vec<f64>) -> Result<Self, DatasetError> {
        self.check(imaginary.len())?;
        Ok(Self { imaginary: Some(imaginary), ..self })
    }

    /// The map every test can take: the efficiency in % over `input voltage` (8 to 20 V, 13 places a volt apart) and
    /// `load current` (0.05 A, then 0.25 to 3 A, 24 places, uneven). The cell at 20 V and 3 A is missing. Its
    /// condition: board B3.
    ///
    /// # Panics
    ///
    /// Never: its axes and cells are fixed.
    pub fn efficiency() -> Self {
        let loads: Vec<f64> = (0..24).map(|i| if i == 0 { 0.05 } else { 0.125 * f64::from(i + 1) }).collect();
        let mut cells = Vec::with_capacity(13 * loads.len());
        for volts in (0..13).map(|i| 8.0 + f64::from(i)) {
            cells.extend(loads.iter().map(|load| {
                let loss = 0.058 * libm::pow(volts / 12.0, 1.4) + 0.038 * load + 0.031 * load * load * (1.15 - 0.012 * volts);
                100.0 * 5.0 * load / (5.0 * load + loss)
            }));
        }
        if let Some(last) = cells.last_mut() {
            *last = f64::NAN;
        }
        let axes = [
            Axis::regular("input voltage", "V", 8.0, 1.0, 13),
            Axis::listed("load current", "A", &loads),
        ];
        let axes = axes.into_iter().collect::<Result<Vec<_>, _>>().expect("the fixed axes rise");
        let conditions = Conditions::new(vec![Condition::text("board", "B3")]).expect("one condition");
        let quantity = Quantity { name: "efficiency".into(), unit: Unit::from("%") };
        Self::new(axes, quantity, conditions, cells).expect("a cell for each of 13 by 24 places")
    }

    /// Refuses a number of cells that is not the axes'.
    fn check(&self, cells: usize) -> Result<(), DatasetError> {
        let places = CellBox::all(&self.axes).count();
        if places.get() == cells as u64 {
            Ok(())
        } else {
            Err(DatasetError::Damaged(format!("{cells} cells for {} places", places.get())))
        }
    }
}

impl GridSource for MemoryGrid {
    fn axes(&self) -> &[Axis] {
        &self.axes
    }

    fn quantity(&self) -> &Quantity {
        &self.quantity
    }

    fn parts(&self) -> Parts {
        if self.imaginary.is_some() { Parts::Complex } else { Parts::One }
    }

    fn conditions(&self) -> &Conditions {
        &self.conditions
    }

    fn cells(&self, cells: &CellBox, part: ReadPart) -> Result<Vec<f64>, DatasetError> {
        cells.check(&self.axes)?;
        let from = match (part, &self.imaginary) {
            (ReadPart::First, _) => &self.first,
            (ReadPart::Imaginary, Some(imaginary)) => imaginary,
            (ReadPart::Imaginary, None) => return Err(DatasetError::Damaged("the grid has no imaginary part".into())),
        };
        // the place of each cell of the box in the whole grid, an axis at a time
        let mut places = vec![0_usize];
        for (at, axis) in self.axes.iter().enumerate() {
            let range = cells.at(at).map_or(0..0, |r| r.start.get() as usize..r.end.get() as usize);
            let side = axis.count() as usize;
            places = places.iter().flat_map(|before| range.clone().map(move |place| before * side + place)).collect();
        }
        Ok(places.iter().filter_map(|at| from.get(*at)).copied().collect())
    }
}

/// A table of fixed columns and cells.
fn made(columns: Vec<Column>, conditions: Vec<Condition>, cells: Vec<Values>) -> HeldTable {
    let columns = Columns::new(columns).expect("the fixed columns are named apart");
    let conditions = Conditions::new(conditions).expect("the conditions are finite and named apart");
    HeldTable::new(columns, conditions, cells).expect("the same number of cells in each column")
}
