//! The example step of the guide to modules (MOD-16): a running mean over a number of rows.
#![forbid(unsafe_code)]

use eventfull_step_module::api::{
    CONTRACT, FindingsOwned, InputInfoOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, RoleNeeded, Rows,
    StepInfoOwned,
};
use eventfull_step_module::module_api::{EntryOwned, PlaceOwned, RunsOwned};
use eventfull_step_module::tables::{CellsOwned, ColumnAt, ColumnOwned, NoteLevel, NoteOwned, Place, Role, name};
use eventfull_step_module::{Desk, Group, Module, Result as StepResult, Step, Work, column, need, settings, share};
use exact_units::units::Item;
use exact_units::{Count, Range};
use shrink_wrap::prelude::*;

/// The most rows the step takes: it holds the whole column.
const ROWS_MAX: u64 = 1_000_000;
/// The rows averaged between two rests, well under a tenth of a second.
const ROWS_PER_TURN: usize = 1000;
/// The column of numbers that is smoothed.
const VALUES: ColumnAt = ColumnAt { table: 0, column: 0 };

/// How the mean is taken.
#[derive_shrink_wrap(owned, derive(Debug, Clone, Copy, PartialEq, Eq))]
pub struct MeanSettings {
    /// The rows each mean is taken over, an odd number: the row itself, and as many before it as after it.
    pub window: Count<Item, u16, Range<3, 1001>>,
}

impl Default for MeanSettings {
    fn default() -> Self {
        Self {
            window: Count::<Item, u16, Range<3, 1001>>::try_new(5).expect("5 is within 3..=1001"),
        }
    }
}

impl Group for MeanSettings {
    const ID: &'static str = "org.example.smoothing.mean";
    const LABEL: &'static str = "Running mean";
    const MODEL: &'static [u8] = ww_api::type_bundle!(crate::MeanSettings);

    fn check(&self) -> core::result::Result<(), (&'static str, String)> {
        // the range is in the type; that the number is odd is not
        if self.window.get().is_multiple_of(2) {
            Err(("window", "The window must be an odd number of rows.".to_owned()))
        } else {
            Ok(())
        }
    }
}

/// The module: its one step and its settings.
pub fn module() -> Module {
    Module::new("org.example.smoothing", "Smoothing", "1.0.0", "MIT OR Apache-2.0")
        .step(RunningMean)
        .group::<MeanSettings>()
        .entry(menu_entry())
}

struct RunningMean;

impl Step for RunningMean {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            id: "running-mean".to_owned(),
            label: "Running mean".to_owned(),
            about: "Averages the rows around each row. A peak narrower than the window comes out lower and wider, and \
                    the first and last rows are smoothed less."
                .to_owned(),
            menu: "Smooth".to_owned(),
            settings: vec![MeanSettings::ID.to_owned()],
            inputs: vec![InputInfoOwned {
                label: "Curve".to_owned(),
                tables_min: 1,
                tables_max: 1,
                needs: vec![need("Values", RoleNeeded::Measured)],
            }],
            drawn: vec![],
        }
    }

    fn check(&self, request: &RequestOwned) -> StepResult<PlanOwned> {
        let window = settings::<MeanSettings>(&request.settings)?.window.get();
        let values = ColumnOwned { role: Role::Measured, ..column(request, VALUES)?.clone() };
        // same unit as the values, under a name of its own
        let taken = ColumnOwned {
            name: name(&format!("removed from {}", values.name)),
            ..values.clone()
        };
        let rows = request.tables.first().map_or(0, |table| table.rows);
        let notes = (rows < u64::from(window)).then(|| NoteOwned {
            level: NoteLevel::Doubtful,
            place: Place::Table(0),
            text: format!("The table has {rows} rows, fewer than the window of {window}."),
        });
        let smoothed = OutputOwned {
            name: "Smoothed".to_owned(),
            rows: Rows::Of { table: 0 },
            columns: vec![
                OutputColumnOwned { column: values, relation: Relation::Replaces(VALUES) },
                OutputColumnOwned { column: taken, relation: Relation::TakenFrom(VALUES) },
            ],
            conditions: vec![],
        };
        Ok(PlanOwned { tables: vec![smoothed], notes: notes.into_iter().collect() })
    }

    fn run(&self, request: RequestOwned, mut desk: Desk) -> Work<StepResult<FindingsOwned>> {
        Box::pin(async move {
            let half = usize::from(settings::<MeanSettings>(&request.settings)?.window.get() / 2);
            // the kit checked the request: one table with one column
            let values = desk.numbers(ROWS_MAX).await?.remove(0).remove(0);
            let mut means = Vec::with_capacity(values.len());
            for from in (0..values.len()).step_by(ROWS_PER_TURN) {
                let to = values.len().min(from + ROWS_PER_TURN);
                means.extend((from..to).map(|row| mean_around(&values, row, half)));
                desk.rest(Some(share(to as f64 / values.len() as f64))).await;
            }
            let taken = values.iter().zip(&means).map(|(value, mean)| value - mean).collect();
            desk.give(0, vec![CellsOwned::numbers(means), CellsOwned::numbers(taken)]).await;
            Ok(FindingsOwned::default())
        })
    }
}

/// The mean of the finite numbers around `row`. A missing number stays missing, which is NaN.
fn mean_around(values: &[f64], row: usize, half: usize) -> f64 {
    if values.get(row).is_none_or(|value| value.is_nan()) {
        return f64::NAN;
    }
    let around = values.get(row.saturating_sub(half)..values.len().min(row + half + 1)).unwrap_or_default();
    let finite = around.iter().filter(|value| value.is_finite());
    let (sum, count) = finite.fold((0.0, 0_u32), |(sum, count), value| (sum + value, count + 1));
    if count == 0 { f64::NAN } else { sum / f64::from(count) }
}

/// The entry in the menu of a table and in that of the modules.
fn menu_entry() -> EntryOwned {
    EntryOwned {
        id: "smooth".to_owned(),
        label: "Smooth with a running mean".to_owned(),
        help: "Averages the rows around each row of a column, and keeps what it took away.".to_owned(),
        places: vec![PlaceOwned::Table { columns: vec![] }, PlaceOwned::Modules],
        group: 0,
        runs: RunsOwned::Work {
            contract: CONTRACT.id.to_owned(),
            name: "running-mean".to_owned(),
        },
    }
}
