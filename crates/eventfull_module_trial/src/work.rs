//! The long call of the trial contract.

use std::thread;
use std::time::{Duration, Instant};

use eventfull_module::{Described, LongWork};
use eventfull_module_api::ReportOwned;
use exact_units::{Millis, Ppm};

/// The longest wait before the work asks again whether it was cancelled.
const ASK_EACH: Duration = Duration::from_millis(5);

/// Waits `pause` and reports, `steps` times, on a thread of its own. A cancel ends it within a few milliseconds.
pub async fn work(module: &Described, steps: u16, pause: Millis<u32>) {
    let pause = Duration::from_millis(pause.get().into());
    module
        .long(move |work| {
            for step in 1..=steps {
                if !paused(work, pause) {
                    return;
                }
                work.report(ReportOwned {
                    text: format!("Step {step} of {steps}"),
                    done: Some(part(step, steps)),
                });
            }
        })
        .await;
}

/// How much of `steps` is done after `step` of them.
fn part(step: u16, steps: u16) -> Ppm<u32> {
    let part = u64::from(step) * 1_000_000 / u64::from(steps);
    Ppm::new(u32::try_from(part).expect("no step comes after the last one"))
}

/// Blocks for `pause`, as work that computes does. Whether nobody cancelled meanwhile.
fn paused(work: &LongWork, pause: Duration) -> bool {
    let start = Instant::now();
    while !work.is_cancelled() {
        let left = pause.saturating_sub(start.elapsed());
        if left.is_zero() {
            return true;
        }
        thread::sleep(left.min(ASK_EACH));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_steps_have_their_parts() {
        assert_eq!(part(1, u16::MAX), Ppm::new(15));
        // more than 32 bits before the division
        assert_eq!(part(4295, u16::MAX), Ppm::new(65_537));
        assert_eq!(part(u16::MAX, u16::MAX), Ppm::new(1_000_000));
    }
}
