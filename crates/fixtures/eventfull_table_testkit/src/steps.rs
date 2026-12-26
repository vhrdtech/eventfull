//! The test every module of steps passes.

use core::cell::Cell;
use core::ops::ControlFlow;
use std::path::Path;

use eventfull_module_api::{GroupValueOwned, Shape, ShapeOwned};
use eventfull_program_testkit::{check_program, check_shape};
use eventfull_step_api::{CONTRACT, FindingsOwned, PlanOwned, RequestOwned, StepInfoOwned, StepModuleDyn, Steps, StepsOwned};
use eventfull_table_api::{BlockOwned, CellsOwned, JobErrorOwned, blocks};
use eventfull_table_client::StepClient;
use eventfull_table_host::{OwnError, Progress, RowSource, RunError, Stepper};
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::shrink_wrap::prelude::*;

use crate::curves::{Table, Twist, tables};
use crate::refusal::{is_bad_call, is_gone, refusal, rows_as_text};

/// Calls after which a run is stopped, each once.
const STOPS_MAX: u32 = 200;
/// Works begun and dropped one after the other: more than a module that forgets to end them can hold.
const DROPPED: usize = 100;

/// What a step made: its plan, its rows in blocks and what it found.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// What it said before.
    pub plan: PlanOwned,
    /// The rows of all tables.
    pub blocks: Vec<BlockOwned>,
    /// What it found beside them.
    pub findings: FindingsOwned,
}

impl Made {
    /// Every number of a column: that at `column` of the table at `table` of the plan. A column of other cells has none.
    pub fn numbers(&self, table: u16, column: usize) -> Vec<f64> {
        let of_table = self.blocks.iter().filter(|block| block.table == table);
        let cells = of_table.filter_map(|block| block.columns.get(column)?.as_numbers());
        cells.flatten().copied().collect()
    }

    /// The same text for the same bits, however the rows were cut.
    fn as_text(&self) -> String {
        let Self { plan, blocks, findings } = self;
        format!("{plan:?}\n{}\n{findings:?}", rows_as_text(blocks).join("\n"))
    }
}

/// Checks that `module` keeps the contract, with every step it has:
///
/// - What it says about itself is what an app accepts, and an app can read the model of every settings group.
/// - Each step works on a plain curve: a slope with two bands, or columns as its needs say. It also works on, or refuses with a
///   reason, tables without rows, with one row, with missing cells, a flat or falling axis, huge and infinite numbers.
/// - The result has the same bits however the rows are cut into blocks, and each time.
/// - Rows that are not what the request said are refused, and so is an end before the last row.
/// - A run stopped at any call is gone, and the module makes the same of the next one.
///
/// Settings are the defaults but for those in `settings`, for a step that needs something drawn. A step's own tests check
/// what its numbers are.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_steps(module: &dyn StepModuleDyn, settings: &[GroupValueOwned]) {
    check_steps_but(module, settings, &[]);
}

/// [check_steps] for a module with steps that need more than the fewest tables and columns of their needs, such as three
/// scans, be they in tables or in columns of one.
///
/// Those with an id in `need_more` must refuse the fewest with a reason. All else is checked with two tables and columns
/// wherever they take so many.
///
/// # Panics
///
/// As [check_steps], and when `need_more` names a step that is not there or takes the fewest.
pub fn check_steps_but(module: &dyn StepModuleDyn, settings: &[GroupValueOwned], need_more: &[&str]) {
    let cx = CallContext::local();
    let shape = block_on(module.module().shape(&cx)).expect("the shape of the module");
    check_shape(&shape);
    let steps = steps_of(&shape).steps;
    for id in need_more {
        assert!(steps.iter().any(|info| info.id == *id), "there is no step {id}");
    }
    for info in steps {
        let settings = given_settings(&shape, &info.settings, settings);
        let needs_more = need_more.contains(&info.id.as_str());
        Checked { module, cx: &cx, info, settings, needs_more }.all();
    }
}

/// Checks that the module `program`, a program of its own, keeps the contract.
///
/// It is checked as by [check_steps] over its standard input and output, and as by [check_program] with its shape file and
/// its end.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_steps_program(program: &Path, settings: &[GroupValueOwned]) {
    check_program::<StepClient>(program, &CONTRACT, |client| check_steps(client, settings));
}

/// The steps a shape tells of.
fn steps_of(shape: &ShapeOwned) -> StepsOwned {
    let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
    let read = Shape::read(&bytes).expect("a shape an app accepts");
    Steps::of(&read).expect("steps an app accepts");
    let served = shape.serves.iter().find(|served| served.contract.crate_id == CONTRACT.id).expect("the contract");
    StepsOwned::from_ww_bytes_owned(&served.about).expect("the steps, read before")
}

/// The groups `named` of the module of `shape`: from `given` where it has them, else the defaults.
pub fn given_settings(shape: &ShapeOwned, named: &[String], given: &[GroupValueOwned]) -> Vec<GroupValueOwned> {
    let value = |id: &String| {
        given.iter().find(|value| value.group == *id).cloned().or_else(|| {
            let group = shape.groups.iter().find(|group| group.id == *id)?;
            Some(GroupValueOwned { group: id.clone(), value: group.initial.clone() })
        })
    };
    named.iter().filter_map(value).collect()
}

/// Runs the step of `request` over `cells`, the columns of each table, given `rows` at a time.
///
/// # Errors
///
/// As [Stepper::check] and [Stepper::run].
pub fn run_step(
    module: &dyn StepModuleDyn,
    info: &StepInfoOwned,
    request: &RequestOwned,
    cells: &[Vec<CellsOwned>],
    rows: usize,
) -> Result<Made, RunError> {
    run_until(module, info, request, cells, rows, None)
}

/// The same, stopped at the call of this number.
fn run_until(
    module: &dyn StepModuleDyn,
    info: &StepInfoOwned,
    request: &RequestOwned,
    cells: &[Vec<CellsOwned>],
    rows: usize,
    stop: Option<u32>,
) -> Result<Made, RunError> {
    let cx = CallContext::local();
    let stepper = Stepper::new(module, &cx, info);
    let plan = block_on(stepper.check(request))?;
    let mut sources: Vec<Box<dyn RowSource + '_>> =
        cells.iter().map(|table| -> Box<dyn RowSource> { Box::new(cut(table, rows)) }).collect();
    let mut blocks = Vec::new();
    let mut sink = |block| {
        blocks.push(block);
        Ok::<(), OwnError>(())
    };
    let calls = Cell::new(0);
    let pace = |_: Progress| {
        calls.set(calls.get() + 1);
        if stop == Some(calls.get()) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let findings = block_on(stepper.run(request, &plan, &mut sources, &mut sink, &pace))?;
    Ok(Made { plan, blocks, findings })
}

/// The rows of `table`, `rows` at a time.
fn cut(table: &[CellsOwned], rows: usize) -> impl FnMut() -> Result<Option<Vec<CellsOwned>>, OwnError> {
    let len = table.first().map_or(0, |cells| cells.values.len());
    let mut from = 0;
    move || {
        if from >= len {
            return Ok(None);
        }
        let end = (from + rows).min(len);
        let part = table.iter().map(|cells| cells.part(from..end)).collect();
        from = end;
        Ok(Some(part))
    }
}

/// One step of a module.
struct Checked<'a> {
    module: &'a dyn StepModuleDyn,
    cx: &'a CallContext,
    info: StepInfoOwned,
    settings: Vec<GroupValueOwned>,
    /// Whether the fewest tables and columns are too few for it.
    needs_more: bool,
}

impl Checked<'_> {
    fn all(&self) {
        if self.needs_more {
            let fewest = self.made("the fewest columns", &tables(&self.info.inputs, Twist::Plain, false), usize::MAX);
            let is_unfit = matches!(fewest, Err(JobErrorOwned::Unfit { .. }));
            assert!(is_unfit, "{}: the fewest columns are not refused as unfit: {fewest:?}", self.info.id);
        }
        let plain = tables(&self.info.inputs, Twist::Plain, self.needs_more);
        let made = self.same_however_cut("a plain curve", &plain);
        let made = made.unwrap_or_else(|e| panic!("{}: a plain curve is refused: {e:?}", self.info.id));
        self.same_however_cut("as many tables and columns as it takes, to two", &tables(&self.info.inputs, Twist::Plain, true))
            .ok();
        for twist in Twist::AWKWARD {
            self.same_however_cut(&format!("{twist:?}"), &tables(&self.info.inputs, twist, self.needs_more))
                .ok();
        }
        self.wrong_calls(&plain);
        self.stopped(&plain, &made);
        self.dropped(&plain);
        assert_eq!(self.made("a plain curve", &plain, usize::MAX), Ok(made), "{}: later the same curve", self.info.id);
    }

    fn request(&self, tables: &[Table]) -> RequestOwned {
        RequestOwned {
            step: self.info.id.clone(),
            tables: tables.iter().map(|table| table.input.clone()).collect(),
            settings: self.settings.clone(),
        }
    }

    /// What it makes of `tables`, as text.
    fn made(&self, case: &str, tables: &[Table], rows: usize) -> Result<String, JobErrorOwned> {
        let cells: Vec<_> = tables.iter().map(|table| table.cells.clone()).collect();
        let made = run_step(self.module, &self.info, &self.request(tables), &cells, rows);
        refusal(&format!("{}, {case}", self.info.id), made).map(|made| made.as_text())
    }

    fn same_however_cut(&self, case: &str, tables: &[Table]) -> Result<String, JobErrorOwned> {
        let whole = self.made(case, tables, usize::MAX);
        for rows in [1, 7] {
            let cut = self.made(case, tables, rows);
            assert!(whole == cut, "{}, {case}: {rows} rows at a time give another result", self.info.id);
        }
        whole
    }

    /// Calls of a host that breaks the contract end the job.
    fn wrong_calls(&self, tables: &[Table]) {
        let request = self.request(tables);
        let begin = || block_on(self.module.begin(self.cx, request.clone())).expect("a plain curve is taken");
        let id = &self.info.id;
        let first = tables.first().map(|table| table.cells.clone()).unwrap_or_default();
        let block = |table| blocks(table, first.clone()).into_iter().next();
        if let (Some(right), Some(elsewhere)) = (block(0), block(u16::MAX)) {
            let short = BlockOwned { columns: Vec::new(), ..right };
            for (case, wrong) in [("a block of no table", elsewhere), ("a block without its columns", short)] {
                let job = begin();
                is_bad_call(&format!("{id}, {case}"), &block_on(self.module.write(self.cx, job, wrong)));
                is_gone(&format!("{id}, {case}"), &block_on(self.module.take(self.cx, job)));
            }
            let job = begin();
            is_bad_call(&format!("{id}, an end before the last row"), &block_on(self.module.finish(self.cx, job)));
        }
        let job = begin();
        is_bad_call(&format!("{id}, a call that is not due"), &block_on(self.module.take(self.cx, job)));
        let no_step = RequestOwned { step: format!("{id}-other"), ..request.clone() };
        let answer = block_on(self.module.begin(self.cx, no_step));
        assert!(answer.is_err(), "{id}: a step that is not there begins");
        let no_table = RequestOwned { tables: Vec::new(), ..request.clone() };
        if self.info.inputs.iter().any(|input| input.tables_min > 0) {
            is_bad_call(&format!("{id}, no table"), &block_on(self.module.check(self.cx, no_table)));
        }
    }

    /// A run stopped at any call leaves nothing behind.
    fn stopped(&self, tables: &[Table], made: &str) {
        let cells: Vec<_> = tables.iter().map(|table| table.cells.clone()).collect();
        for stop in 1..=STOPS_MAX {
            match run_until(self.module, &self.info, &self.request(tables), &cells, 50, Some(stop)) {
                Err(RunError::Stopped) => {}
                Ok(whole) => {
                    assert_eq!(whole.as_text(), made, "{}: another result after it was stopped", self.info.id);
                    return;
                }
                Err(e) => panic!("{}: stopped at call {stop}: {e:?}", self.info.id),
            }
        }
    }

    /// Works that are begun and dropped make room for others.
    fn dropped(&self, tables: &[Table]) {
        for _ in 0..DROPPED {
            let job = block_on(self.module.begin(self.cx, self.request(tables)));
            let job = job.unwrap_or_else(|e| panic!("{}: a dropped work keeps its place: {e:?}", self.info.id));
            block_on(self.module.cancel(self.cx, job)).expect("a work can be cancelled");
            is_gone(&self.info.id, &block_on(self.module.finish(self.cx, job)));
        }
    }
}
