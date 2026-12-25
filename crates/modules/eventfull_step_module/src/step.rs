//! What an author writes.

use eventfull_module_kit::{Result, Work, unfit};
use eventfull_step_api::{FindingsOwned, KindNeeded, NeedOwned, PlanOwned, RequestOwned, RoleNeeded, StepInfoOwned};
use eventfull_table_api::{ColumnAt, ColumnOwned, Place};

use crate::Desk;

/// What makes a better table of a table.
pub trait Step: Send + Sync + 'static {
    /// What it is, which tables it takes and which settings it reads.
    fn info(&self) -> StepInfoOwned;

    /// What would come out. The request fits [info](Self::info): its tables, their columns and all settings are there, and
    /// what the settings say is still to be checked. Starts nothing.
    ///
    /// # Errors
    ///
    /// Why the step can't work on this, with the place or the setting.
    fn check(&self, request: &RequestOwned) -> Result<PlanOwned>;

    /// The work on a `request` that [check](Self::check) took: it takes the rows from `desk`, gives those of the tables it
    /// planned in their order, and ends with what it found.
    ///
    /// It never waits for anything but its desk: no timer, no thread, no file of its own. Between two waits it computes for
    /// a tenth of a second at most, then [rests](Desk::rest), so that the app can show how far it is and stop it.
    ///
    /// The same input gives the same bits, however the rows are cut into blocks.
    fn run(&self, request: RequestOwned, desk: Desk) -> Work<Result<FindingsOwned>>;
}

/// The column at `at` of a request.
///
/// # Errors
///
/// It is not there: the request does not fit what the step said it needs.
pub fn column(request: &RequestOwned, at: ColumnAt) -> Result<&ColumnOwned> {
    let table = request.tables.get(usize::from(at.table));
    let column = table.and_then(|table| table.columns.get(usize::from(at.column)));
    column
        .map(|input| &input.column)
        .ok_or_else(|| unfit(Place::Column(at), "The step needs another column."))
}

/// The need for one column of numbers, which the person sees as `label`.
pub fn need(label: &str, role: RoleNeeded) -> NeedOwned {
    NeedOwned {
        label: label.to_owned(),
        kind: KindNeeded::Number,
        role,
        columns_min: 1,
        columns_max: 1,
    }
}
