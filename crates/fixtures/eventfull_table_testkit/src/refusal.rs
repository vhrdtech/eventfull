//! Refusals a module may give, told from faults.

use eventfull_table_api::{BlockOwned, JobErrorOwned};
use eventfull_table_host::RunError;
use wire_weaver::call::CallError;

/// The refusal in `result`. A module may refuse for its data or a setting, with a reason; anything else is a fault.
///
/// # Errors
///
/// The refusal.
///
/// # Panics
///
/// On a fault, with `case`.
pub fn refusal<T>(case: &str, result: Result<T, RunError>) -> Result<T, JobErrorOwned> {
    match result {
        Ok(right) => Ok(right),
        Err(RunError::Module(error)) => {
            let reason = match &error {
                JobErrorOwned::Unfit { reason, .. } | JobErrorOwned::Setting { reason, .. } | JobErrorOwned::TooLarge { reason } => reason,
                other => panic!("{case}: a fault, not a refusal: {other:?}"),
            };
            assert!(!reason.trim().is_empty(), "{case}: refused without a reason: {error:?}");
            Err(error)
        }
        Err(error) => panic!("{case}: {error}: {error:?}"),
    }
}

/// Fails unless `result` tells the host that it broke the contract.
///
/// # Panics
///
/// It does not, with `case`.
pub fn is_bad_call<T: core::fmt::Debug>(case: &str, result: &Result<T, CallError<JobErrorOwned>>) {
    assert!(matches!(result, Err(CallError::Api(JobErrorOwned::BadCall { .. }))), "{case}: taken: {result:?}");
}

/// Fails unless `result` says that no such job runs.
///
/// # Panics
///
/// It does not, with `case`.
pub fn is_gone<T: core::fmt::Debug>(case: &str, result: &Result<T, CallError<JobErrorOwned>>) {
    assert!(
        matches!(result, Err(CallError::Api(JobErrorOwned::NoJob))),
        "{case}: the job still runs: {result:?}"
    );
}

/// The rows of blocks as text, the same for the same bits however the blocks are cut: one line per table, row and column.
pub(crate) fn rows_as_text(blocks: &[BlockOwned]) -> Vec<String> {
    let mut lines = Vec::new();
    for block in blocks {
        let rows = block.columns.first().map_or(0, |cells| cells.values.len());
        for row in 0..rows {
            for (column, cells) in block.columns.iter().enumerate() {
                let cell = cells.part(row..row + 1);
                lines.push(format!("{} {column} {cell:?}", block.table));
            }
        }
    }
    lines
}
