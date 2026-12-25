//! The way of a table through all of it: a file, a reader, a table, a long step, a table again.

use core::cell::Cell;
use core::ops::ControlFlow;

use eventfull_curve::{BaselineSettings, Curve, CurveError, Run, Turn, remove_baseline, remove_baseline_in_turns};
use eventfull_dataset::{TableSource as _, Values};
use eventfull_dataset_blocks::{SentRows, TableBuilder, columns, conditions, sent_conditions, sent_input_columns};
use eventfull_reader_module::api::PartShapeOwned;
use eventfull_step_module::api::{
    FindingsOwned, InputColumnOwned, InputInfoOwned, InputOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned,
    RoleNeeded, Rows, StepInfoOwned,
};
use eventfull_step_module::tables::{BlockOwned, CellsOwned, ColumnAt, ColumnOwned, JobErrorOwned, Place};
use eventfull_step_module::{Desk, Module, Result, Step, Work, column, need, share, unfit, value};
use eventfull_table_host::{OwnError, Progress, RowSource, Stepper};
use eventfull_table_testkit::{check_steps, read_all};
use eventfull_table_trial::{CountsSettings, counts_file, readers};
use futures_lite::future::block_on;
use wire_weaver::CallContext;

const COUNTS: ColumnAt = ColumnAt { table: 0, column: 0 };

/// Takes the baseline of `eventfull_curve` away, over the rows.
struct Baseline;

fn refused(error: CurveError) -> JobErrorOwned {
    unfit(Place::Column(COUNTS), format!("{error}."))
}

fn settings() -> BaselineSettings {
    BaselineSettings::arpls(1e5).unwrap()
}

/// `run` to its end, a turn between two rests.
async fn through<T>(desk: &mut Desk, mut run: Run<T>) -> Result<T> {
    loop {
        match run.turn().map_err(refused)? {
            Turn::More(rest) => {
                desk.rest(Some(share(rest.done()))).await;
                run = rest;
            }
            Turn::Done(made) => return Ok(made),
        }
    }
}

impl Step for Baseline {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            id: "baseline".into(),
            label: "Take the baseline away".into(),
            about: "Takes a smooth baseline away.".into(),
            menu: "Baseline".into(),
            settings: vec![],
            inputs: vec![InputInfoOwned {
                label: "Curve".into(),
                tables_min: 1,
                tables_max: 1,
                needs: vec![need("Counts", RoleNeeded::Measured)],
            }],
            drawn: vec![],
        }
    }

    fn check(&self, request: &RequestOwned) -> Result<PlanOwned> {
        let counts = column(request, COUNTS)?;
        let baseline = ColumnOwned { name: "baseline".into(), ..counts.clone() };
        let made = |column, relation| OutputColumnOwned { column, relation };
        let table = OutputOwned {
            name: "Without baseline".into(),
            rows: Rows::Of { table: 0 },
            columns: vec![
                made(counts.clone(), Relation::Replaces(COUNTS)),
                made(baseline, Relation::TakenFrom(COUNTS)),
            ],
            conditions: vec![],
        };
        Ok(PlanOwned { tables: vec![table], notes: vec![] })
    }

    fn run(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<FindingsOwned>> {
        Box::pin(async move {
            let y = desk.numbers(1_000_000).await?.remove(0).remove(0);
            let x: Vec<f64> = (0..y.len()).map(|row| row as f64).collect();
            let run = remove_baseline_in_turns(&Curve::new(&x, &y).map_err(refused)?, &settings());
            let made = through(&mut desk, run).await?;
            desk.give(0, vec![CellsOwned::numbers(made.y), CellsOwned::numbers(made.removed)]).await;
            Ok(FindingsOwned::default())
        })
    }
}

/// A curve long enough for a step of several turns.
fn counts() -> Vec<u16> {
    let band = |row: u32| 4000 / (1 + (i64::from(row) - 30_000).pow(2) / 40_000);
    (0..60_000_u32)
        .map(|row| u16::try_from(i64::from(200 + row / 300 + row * 7919 % 11) + band(row)).unwrap())
        .collect()
}

#[test]
fn a_file_becomes_a_table_and_a_long_step_makes_another() {
    let reader = readers();
    let counts = counts();
    let file = counts_file(&[("Sample 7", &counts)], &[]);
    let given = vec![value(&CountsSettings::default()).unwrap()];
    let (found, blocks, _) = read_all(&reader, &reader.readers().readers[0], "a.cnt", &file, given).unwrap();
    let PartShapeOwned::Table { columns: read, .. } = &found.parts[0].shape else {
        panic!("a table: {found:?}");
    };
    let mut table = TableBuilder::new(columns(read).unwrap(), conditions(&found.parts[0].conditions).unwrap());
    for block in &blocks {
        table.add(block).unwrap();
    }
    let table = table.finish().unwrap();

    let steps = Module::new("org.example.steps", "Steps", "1.0.0", "MIT").step(Baseline);
    let picked = table.columns().places();
    let mut rows = SentRows::new(&table, picked.clone());
    let sent = sent_input_columns(table.columns(), &picked).unwrap();
    let request = RequestOwned {
        step: "baseline".into(),
        tables: vec![InputOwned {
            input: 0,
            name: found.parts[0].name.clone(),
            columns: sent.into_iter().map(|column| InputColumnOwned { need: 0, column }).collect(),
            conditions: sent_conditions(table.conditions()),
            rows: rows.rows(),
        }],
        settings: vec![],
    };
    let (cx, info) = (CallContext::local(), &steps.steps().steps[0]);
    let stepper = Stepper::new(&steps, &cx, info);
    let plan = block_on(stepper.check(&request)).unwrap();
    let described: Vec<_> = plan.tables[0].columns.iter().map(|made| made.column.clone()).collect();
    let mut result = TableBuilder::new(columns(&described).unwrap(), table.conditions().clone());
    let mut sources: [Box<dyn RowSource>; 1] = [Box::new(move || rows.next_rows().map_err(OwnError::from))];
    let mut sink = |block: BlockOwned| result.add(&block).map_err(OwnError::from);
    let told = Cell::new(0);
    let pace = |progress: Progress| {
        told.set(told.get() + u32::from(progress.done.is_some_and(|done| done.value > 0)));
        ControlFlow::Continue(())
    };
    block_on(stepper.run(&request, &plan, &mut sources, &mut sink, &pace)).unwrap();
    assert!(told.get() > 1, "a long step says how far it is, and can be stopped there");

    let result = result.finish().unwrap();
    assert_eq!(result.row_count(), table.row_count());
    let y: Vec<f64> = counts.iter().copied().map(f64::from).collect();
    let x: Vec<f64> = (0..y.len()).map(|row| row as f64).collect();
    let whole = remove_baseline(&Curve::new(&x, &y).unwrap(), &settings()).unwrap();
    let page = result
        .rows(
            &result.columns().places(),
            eventfull_dataset::RowIndex::new(0)..eventfull_dataset::RowIndex::new(1000),
        )
        .unwrap();
    let [(_, first), (_, second)] = page.columns() else {
        panic!("two columns")
    };
    assert_eq!(*first, Values::Numbers(whole.y[..1000].to_vec()));
    assert_eq!(*second, Values::Numbers(whole.removed[..1000].to_vec()));
}

#[test]
fn a_step_of_the_curve_crate_keeps_the_contract() {
    check_steps(&Module::new("org.example.steps", "Steps", "1.0.0", "MIT").step(Baseline), &[]);
}
