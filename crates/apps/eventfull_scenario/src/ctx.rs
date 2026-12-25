//! What a step records besides its time: [Metric]s and [Check]s, in a [StepCtx].

/// One number a step measured or counted.
#[derive(Debug, Clone, PartialEq)]
pub struct Metric {
    /// Its name, unique in the step: `items written`, `open p50`.
    pub name: String,
    pub value: f64,
    /// Its unit: `ms`, `B`, `items`; empty for a plain number.
    pub unit: &'static str,
}

/// One thing a step checked against what the scenario wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What was checked: `layers after the rerun`.
    pub name: String,
    pub passed: bool,
    /// What was found, shown when it failed: `2 layers, 1 expected`.
    pub detail: String,
}

/// What one step records.
#[derive(Debug, Default)]
pub struct StepCtx {
    pub(crate) metrics: Vec<Metric>,
    pub(crate) checks: Vec<Check>,
}

impl StepCtx {
    /// Records `value` in `unit` as `name`.
    pub fn metric(&mut self, name: impl Into<String>, value: f64, unit: &'static str) {
        self.metrics.push(Metric { name: name.into(), value, unit });
    }

    /// Records a count of `unit` as `name`.
    #[expect(clippy::cast_precision_loss, reason = "a count of a scenario stays far below 2^53")]
    pub fn count(&mut self, name: impl Into<String>, n: u64, unit: &'static str) {
        self.metric(name, n as f64, unit);
    }

    /// Records a duration as `name`, in milliseconds.
    pub fn millis(&mut self, name: impl Into<String>, d: std::time::Duration) {
        self.metric(name, d.as_secs_f64() * 1e3, "ms");
    }

    /// Records check `name`: passed when `passed`; `detail` says what was found. Returns `passed`.
    pub fn check(&mut self, name: impl Into<String>, passed: bool, detail: impl Into<String>) -> bool {
        self.checks.push(Check { name: name.into(), passed, detail: detail.into() });
        passed
    }

    /// Records check `name`: passed when `found == expected`; when not, the detail names both.
    pub fn check_eq<T: PartialEq + std::fmt::Debug>(&mut self, name: impl Into<String>, found: &T, expected: &T) -> bool {
        let passed = found == expected;
        let detail = if passed {
            String::new()
        } else {
            format!("{found:?}, {expected:?} expected")
        };
        self.check(name, passed, detail)
    }
}
