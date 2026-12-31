//! The example call of the guide to modules (MOD-31): how long a selection is in all.
#![forbid(unsafe_code)]

use eventfull_call_module::api::{CallInfoOwned, CalledOwned, ClickedOwned};
use eventfull_call_module::module_api::{Effect, EntryOwned, PlaceOwned, RunsOwned};
use eventfull_call_module::time::{Clock, Rounding, Tick, TickSpan};
use eventfull_call_module::{Answer, Desk, Module, done, failed, unfit};

/// The name of the call, and the id of its menu entry.
const MEASURE: &str = "measure";
/// The spans added up between two reports.
const SPANS_PER_REPORT: usize = 256;

/// The module: its one call and the menu entry that makes it.
pub fn module() -> Module {
    Module::new("org.example.selection", "Selection", "1.0.0", "MIT OR Apache-2.0")
        .call(CallInfoOwned { name: MEASURE.to_owned(), settings: vec![] }, measure)
        .entry(menu_entry())
}

/// The entry in the menu of what is selected in a lane, whatever its track holds.
fn menu_entry() -> EntryOwned {
    EntryOwned {
        id: MEASURE.to_owned(),
        label: "Measure the selection".to_owned(),
        help: "Says how long the selected spans are in all.".to_owned(),
        places: vec![PlaceOwned::Selection { fits: vec![] }],
        group: 0,
        runs: RunsOwned::Call { name: MEASURE.to_owned(), effect: Effect::Read },
    }
}

async fn measure(called: CalledOwned, desk: Desk) -> Answer {
    let ClickedOwned::Selection { clock, spans, .. } = called.clicked else {
        return unfit("Select a part of a lane first.");
    };
    let clock = Clock::try_from(&clock).map_err(failed)?;
    let mut total = 0;
    for (at, part) in spans.chunks(SPANS_PER_REPORT).enumerate() {
        let share = (at * SPANS_PER_REPORT) as f64 / spans.len() as f64;
        desk.report("Adding up the spans", share).await;
        total = part
            .iter()
            .try_fold(total, |total, span| length(*span)?.checked_add(total))
            .ok_or_else(|| failed("The selection is too long."))?;
    }
    match clock.display(Tick(total), Rounding::NearestEven) {
        Some(length) => done(format!("{} spans, {length} in all.", spans.len())),
        None => unfit("The clock of this lane does not count time."),
    }
}

/// The ticks from the start of `span` to its end.
fn length(span: TickSpan) -> Option<i64> {
    span.len().map(|ticks| ticks.0)
}
