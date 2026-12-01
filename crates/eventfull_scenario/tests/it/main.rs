//! eventfull_scenario's tests: a counting scenario run headless and on a worker, and its report tables.

use std::sync::{Arc, Barrier};

use eventfull_scenario::{
    Command, Event, Options, Scenario, ScenarioEntry, Setup, Stage, StepCtx, StepError, StepInfo, Worker, WorkerError, find, run,
};

const STEPS: &[StepInfo] = &[
    StepInfo { name: "one", about: "counts one" },
    StepInfo {
        name: "two",
        about: "counts two, fails a check when the seed is 2",
    },
    StepInfo { name: "three", about: "counts three, fails when the seed is 3" },
];

/// Counts its steps; the seed picks what goes wrong.
struct Counting {
    seed: u64,
    done: u64,
}

impl Scenario for Counting {
    fn steps(&self) -> &'static [StepInfo] {
        STEPS
    }

    fn step(&mut self, i: usize, ctx: &mut StepCtx) -> Result<(), StepError> {
        if i == 2 && self.seed == 3 {
            return Err("the third step fails".into());
        }
        self.done += 1;
        ctx.count("done", self.done, "steps");
        ctx.check("not the second step of seed 2", !(i == 1 && self.seed == 2), "seed 2");
        Ok(())
    }

    fn stage(&self) -> Stage {
        Stage { notes: vec![format!("done {}", self.done)], ..Stage::default() }
    }
}

#[expect(clippy::unnecessary_wraps, reason = "the signature ScenarioEntry::make takes")]
fn make(setup: &Setup<'_>) -> Result<Box<dyn Scenario>, StepError> {
    assert!(setup.scratch.is_dir(), "the scratch folder is made before the scenario");
    Ok(Box::new(Counting { seed: setup.seed, done: 0 }))
}

inventory::submit! { ScenarioEntry { name: "counting", title: "Counts", about: "Counts its steps.", make } }

fn options(seed: u64) -> Options {
    Options { seed, ..Options::default() }
}

#[test]
fn a_run_times_every_step_in_order() {
    let r = run(find("counting").expect("registered"), &options(1)).expect("made");
    assert!(r.passed(), "{:?}", r.failures());
    let names: Vec<&str> = r.steps.iter().map(|s| s.name).collect();
    assert_eq!(names, ["one", "two", "three"]);
    let done: Vec<f64> = r.steps.iter().filter_map(|s| s.metrics.first()).map(|m| m.value).collect();
    assert_eq!(done, [1.0, 2.0, 3.0]);
}

#[test]
fn a_failed_check_goes_on_and_a_failed_step_stops() {
    let r = run(find("counting").expect("registered"), &options(2)).expect("made");
    assert_eq!(r.steps.len(), 3, "a failed check does not stop the run");
    assert!(!r.passed());
    assert_eq!(r.failures(), ["two: not the second step of seed 2: seed 2"]);
    let r = run(find("counting").expect("registered"), &options(3)).expect("made");
    assert_eq!(r.steps.len(), 2, "the failed step is not among them");
    assert_eq!(r.failed, Some(("three", "the third step fails".to_owned())));
}

#[test]
fn the_tables_hold_a_row_per_step_metric_and_check() {
    let r = run(find("counting").expect("registered"), &options(3)).expect("made");
    let [steps, metrics, checks] = r.tables();
    assert_eq!(steps.id, "counting.steps");
    assert_eq!(steps.columns, ["step", "wall ms", "CPU ms", "checks"]);
    assert_eq!(steps.rows.len(), 3, "two steps and the failed one");
    assert_eq!(metrics.columns, ["step", "metric", "value", "unit"]);
    assert_eq!(metrics.rows.len(), 2);
    assert_eq!(checks.rows.len(), 2);
    assert_eq!(steps.cell("three", "checks").and_then(|c| c.as_text()), Some("failed: the third step fails"));
}

/// Every event of `w` until `stop` says so.
fn events_until(w: &Worker, stop: impl Fn(&Event) -> bool) -> Vec<Event> {
    let mut out = Vec::new();
    while let Some(e) = w.wait() {
        let last = stop(&e);
        out.push(e);
        if last {
            break;
        }
    }
    out
}

fn kinds(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .map(|e| match e {
            Event::Made { .. } => "made".to_owned(),
            Event::NotMade(_) => "not made".to_owned(),
            Event::Started(i) => format!("started {i}"),
            Event::Done { step, stage } => format!("done {} ({})", step.name, stage.notes.join(" ")),
            Event::Failed { step, .. } => format!("failed {step}"),
            Event::Finished => "finished".to_owned(),
        })
        .collect()
}

#[test]
fn a_worker_steps_when_asked_and_runs_the_rest() {
    let w = Worker::spawn(find("counting").expect("registered"), options(1), Arc::new(|| {})).expect("spawned");
    let made = events_until(&w, |e| matches!(e, Event::Made { .. }));
    assert_eq!(kinds(&made), ["made"]);
    w.send(Command::Step).expect("taken");
    let first = events_until(&w, |e| matches!(e, Event::Done { .. }));
    assert_eq!(kinds(&first), ["started 0", "done one (done 1)"]);
    w.send(Command::RunAll).expect("taken");
    let rest = events_until(&w, |e| matches!(e, Event::Finished));
    assert_eq!(kinds(&rest), ["started 1", "done two (done 2)", "started 2", "done three (done 3)", "finished"]);
}

#[test]
fn a_worker_tells_a_failed_step_and_ends() {
    let w = Worker::spawn(find("counting").expect("registered"), options(3), Arc::new(|| {})).expect("spawned");
    w.send(Command::RunAll).expect("taken");
    let all = events_until(&w, |e| matches!(e, Event::Failed { .. }));
    assert_eq!(kinds(&all).last().map(String::as_str), Some("failed 2"));
    assert!(w.wait().is_none(), "the worker ended");
    assert!(w.send(Command::Step).is_err(), "and takes no more commands");
}

/// Holds the thread that drops it until the other side of the barrier comes.
struct Held(Arc<Barrier>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.wait();
    }
}

#[test]
fn a_worker_that_ended_for_wait_refuses_commands_before_its_thread_is_gone() {
    // The worker drops its wake hook right after its end of the events, so `Held` stops the thread there.
    let release = Arc::new(Barrier::new(2));
    let held = Held(Arc::clone(&release));
    let wake = Arc::new(move || {
        let _held = &held;
    });
    let w = Worker::spawn(find("counting").expect("registered"), options(3), wake).expect("spawned");
    w.send(Command::RunAll).expect("taken");
    events_until(&w, |_| false);
    let sent = w.send(Command::Step);
    release.wait();
    assert!(matches!(sent, Err(WorkerError::Ended)), "{sent:?}");
}

#[test]
fn sizes_read_back_from_their_names() {
    for s in eventfull_scenario::Size::ALL {
        assert_eq!(s.as_str().parse(), Ok(s));
    }
    assert!("huge".parse::<eventfull_scenario::Size>().is_err());
}
