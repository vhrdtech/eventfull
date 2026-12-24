//! The long call of the trial contract.

use std::time::Duration;

use eventfull_module::Described;
use eventfull_module_api::ReportOwned;
use exact_units::Ppm;

/// Waits `pause_ms` and reports, `steps` times.
pub async fn work(module: &Described, steps: u16, pause_ms: u32) {
    for step in 1..=steps {
        tokio::time::sleep(Duration::from_millis(pause_ms.into())).await;
        module.report(ReportOwned {
            text: format!("Step {step} of {steps}"),
            done: Some(Ppm::new(u32::from(step) * 1_000_000 / u32::from(steps))),
        });
    }
}
