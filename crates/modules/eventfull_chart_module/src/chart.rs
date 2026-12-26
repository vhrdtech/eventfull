//! What an author writes.

use eventfull_chart_api::{ChartInfoOwned, RequestOwned};
use eventfull_module_kit::{Result, Work};
use eventfull_table_api::{KindNeeded, NeedOwned, RoleNeeded};

use crate::{Desk, Sent};

/// A chart that a module draws.
pub trait Chart: Send + Sync + 'static {
    /// What it is, which tables it takes, which settings it reads and what its clicks may name.
    fn info(&self) -> ChartInfoOwned;

    /// Draws one picture for `request`, which fits [info](Self::info): its tables, their columns and all settings are there.
    /// What the settings say is still to be checked. Rows come from `desk`.
    ///
    /// A click may set a property only where [may_set](RequestOwned::may_set) says so: without it such a drawing is
    /// refused as a whole.
    ///
    /// It never waits for anything but its desk: no timer, no thread, no file of its own. Between two waits it computes for
    /// a tenth of a second at most, then [rests](Desk::rest). The person may be moving the view: a picture that comes
    /// quickly is worth more than a finer one.
    ///
    /// The same input gives the same picture, however the rows are cut into blocks.
    fn draw(&self, request: RequestOwned, desk: Desk) -> Work<Result<Sent>>;
}

/// The need for one column, which the person sees as `label`.
pub fn need(label: &str, kind: KindNeeded, role: RoleNeeded) -> NeedOwned {
    NeedOwned {
        label: label.to_owned(),
        kind,
        role,
        columns_min: 1,
        columns_max: 1,
    }
}
