//! A [ScenarioRun] as report tables: its steps, its metrics and its checks, in long form.

use ww_tape_bench_report::{Cell, Table};

use crate::run::ScenarioRun;

/// Columns of `<name>.steps`.
pub(crate) const STEP_COLUMNS: [&str; 4] = ["step", "wall ms", "CPU ms", "checks"];
/// Columns of `<name>.metrics`: one row per metric, so a new metric needs no new column.
pub(crate) const METRIC_COLUMNS: [&str; 4] = ["step", "metric", "value", "unit"];
/// Columns of `<name>.checks`.
pub(crate) const CHECK_COLUMNS: [&str; 4] = ["step", "check", "result", "detail"];

impl ScenarioRun {
    /// Its tables: `<name>.steps`, `<name>.metrics`, `<name>.checks`. A failed step is a row of the steps table
    /// whose checks cell says why.
    pub fn tables(&self) -> [Table; 3] {
        let mut steps = Table::new(&format!("{}.steps", self.name), &format!("{}: steps", self.name), &STEP_COLUMNS);
        let mut metrics = Table::new(&format!("{}.metrics", self.name), &format!("{}: metrics", self.name), &METRIC_COLUMNS);
        let mut checks = Table::new(&format!("{}.checks", self.name), &format!("{}: checks", self.name), &CHECK_COLUMNS);
        for s in &self.steps {
            let passed = s.checks.iter().filter(|c| c.passed).count();
            steps.row(vec![
                Cell::text(s.name),
                Cell::num(s.wall.as_secs_f64() * 1e3, 3),
                s.cpu.map_or_else(|| Cell::text("-"), |c| Cell::num(c.as_secs_f64() * 1e3, 3)),
                Cell::text(format!("{passed}/{}", s.checks.len())),
            ]);
            for m in &s.metrics {
                metrics.row(vec![
                    Cell::text(s.name),
                    Cell::text(m.name.clone()),
                    Cell::num(m.value, digits(m.value)),
                    Cell::text(m.unit),
                ]);
            }
            for c in &s.checks {
                let result = if c.passed { "passed" } else { "failed" };
                checks.row(vec![
                    Cell::text(s.name),
                    Cell::text(c.name.clone()),
                    Cell::text(result),
                    Cell::text(c.detail.clone()),
                ]);
            }
        }
        if let Some((step, why)) = &self.failed {
            steps.row(vec![
                Cell::text(*step),
                Cell::text("-"),
                Cell::text("-"),
                Cell::text(format!("failed: {why}")),
            ]);
        }
        [steps, metrics, checks]
    }
}

/// Decimals for `v`: none for a whole number, three else.
fn digits(v: f64) -> u8 {
    if v.fract() == 0.0 { 0 } else { 3 }
}
