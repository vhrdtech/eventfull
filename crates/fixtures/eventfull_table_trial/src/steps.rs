//! The honest steps.

use eventfull_step_module::api::{
    FigureOwned, FindingsOwned, InputInfoOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, RoleNeeded, Rows,
    StepInfoOwned,
};
use eventfull_step_module::tables::{CellsOwned, ColumnAt, MarkAt, MarkOwned, Measure, NoteLevel, NoteOwned, Place};
use eventfull_step_module::{Desk, Group as _, Module, Result, Step, Work, column, need, settings, share, unfit};

use crate::ScaleSettings;

/// An honest module of two steps.
pub fn steps() -> Module {
    Module::new("tech.vhrd.trial-steps", "Trial steps", "1.0.0", "MIT")
        .step(Scale)
        .step(Floor)
        .group::<ScaleSettings>()
}

/// Multiplies each number as it comes: it holds one block at a time.
struct Scale;

/// Takes the least number away: it needs all of them first.
struct Floor;

/// The rows [Floor] takes.
const FLOOR_ROWS_MAX: u64 = 1_000_000;

/// The column of numbers both work on.
const COUNTS: ColumnAt = ColumnAt { table: 0, column: 1 };

fn info(id: &str, label: &str, about: &str, settings: &[&str]) -> StepInfoOwned {
    StepInfoOwned {
        id: id.to_owned(),
        label: label.to_owned(),
        about: about.to_owned(),
        menu: "Trial".to_owned(),
        settings: settings.iter().map(|id| (*id).to_owned()).collect(),
        inputs: vec![InputInfoOwned {
            label: "Curve".to_owned(),
            tables_min: 1,
            tables_max: 1,
            needs: vec![need("Across", RoleNeeded::Independent), need("Counts", RoleNeeded::Measured)],
        }],
        drawn: vec![],
    }
}

/// A plan of one table, row for row that of the curve, whose only column replaces the counts.
fn plan(request: &RequestOwned, name: &str) -> Result<PlanOwned> {
    let counts = column(request, COUNTS)?.clone();
    Ok(PlanOwned {
        tables: vec![OutputOwned {
            name: name.to_owned(),
            rows: Rows::Of { table: 0 },
            columns: vec![OutputColumnOwned { column: counts, relation: Relation::Replaces(COUNTS) }],
            conditions: vec![],
        }],
        notes: vec![],
    })
}

impl Step for Scale {
    fn info(&self) -> StepInfoOwned {
        info("scale", "Scale", "Multiplies the counts.", &[ScaleSettings::ID])
    }

    fn check(&self, request: &RequestOwned) -> Result<PlanOwned> {
        settings::<ScaleSettings>(&request.settings)?;
        plan(request, "Scaled")
    }

    fn run(&self, request: RequestOwned, mut desk: Desk) -> Work<Result<FindingsOwned>> {
        Box::pin(async move {
            let factor = settings::<ScaleSettings>(&request.settings)?.factor;
            while let Some(mut block) = desk.next().await {
                let counts = block.columns.remove(1);
                let counts = counts.as_numbers().ok_or_else(|| unfit(Place::Column(COUNTS), "The counts are no numbers."))?;
                desk.give(0, vec![CellsOwned::numbers(counts.iter().map(|count| count * factor).collect())]).await;
            }
            Ok(FindingsOwned::default())
        })
    }
}

impl Step for Floor {
    fn info(&self) -> StepInfoOwned {
        info(
            "floor",
            "Take the floor away",
            "Takes the least count away. A single dip pulls the whole curve up.",
            &[],
        )
    }

    fn check(&self, request: &RequestOwned) -> Result<PlanOwned> {
        plan(request, "Without floor")
    }

    fn run(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<FindingsOwned>> {
        Box::pin(async move {
            let mut columns = desk.numbers(FLOOR_ROWS_MAX).await?.remove(0);
            let (mut counts, across) = (columns.remove(1), columns.remove(0));
            let finite = across.iter().zip(&counts).filter(|(x, count)| x.is_finite() && count.is_finite());
            let least = finite.min_by(|a, b| a.1.total_cmp(b.1));
            let (at, floor) = least
                .map(|(x, count)| (*x, *count))
                .ok_or_else(|| unfit(Place::Column(COUNTS), "The curve has no counts."))?;
            let len = counts.len();
            for (n, part) in counts.chunks_mut(100).enumerate() {
                for count in part {
                    *count -= floor;
                }
                desk.rest(Some(share((n * 100) as f64 / len as f64))).await;
            }
            desk.give(0, vec![CellsOwned::numbers(counts)]).await;
            let measure = Measure { value: floor, error: None };
            Ok(FindingsOwned {
                bands: vec![],
                band_pairs: vec![],
                marks: vec![MarkOwned {
                    across: ColumnAt { table: 0, column: 0 },
                    name: "Floor".to_owned(),
                    at: MarkAt::Point(at),
                }],
                figures: vec![FigureOwned {
                    name: "Floor".to_owned(),
                    unit: String::new(),
                    place: Place::Table(0),
                    number: measure,
                }],
                limits: vec![],
                notes: vec![NoteOwned {
                    level: NoteLevel::Told,
                    place: Place::All,
                    text: "The least count was taken away.".to_owned(),
                }],
            })
        })
    }
}
