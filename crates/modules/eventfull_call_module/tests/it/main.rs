//! The kit alone: what it refuses before an author's function runs, the reports, and when a module is settled.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::future::pending;
use std::pin::pin;

use eventfull_call_module::api::{
    CONTRACT, CallDoneOwned, CallFaultOwned, CallInfoOwned, CallModule, CalledOwned, CallsError, ClickedOwned,
};
use eventfull_call_module::module_api::{Effect, EntryOwned, Module as _, PlaceOwned, REPORT_MAX, ReportOwned, RunsOwned, ShapeError};
use eventfull_call_module::{Answer, Desk, Module, ModuleFault, done, failed};
use futures_lite::future::{block_on, poll_once};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, ItemStream, next_item};

fn info(name: &str) -> CallInfoOwned {
    CallInfoOwned { name: name.into(), settings: vec![] }
}

fn entry(name: &str) -> EntryOwned {
    EntryOwned {
        id: name.into(),
        label: name.into(),
        help: "Does one thing.".into(),
        places: vec![PlaceOwned::Modules],
        group: 0,
        runs: RunsOwned::Call { name: name.into(), effect: Effect::Edit },
    }
}

/// Three steps, each told.
async fn steps(_: CalledOwned, desk: Desk) -> Answer {
    for step in 1..=3 {
        desk.report(format!("Step {step} of 3"), f64::from(step) / 3.0).await;
    }
    done("Three steps are\ndone.")
}

/// One report as long as an author can make it, then never an answer.
async fn waits(_: CalledOwned, desk: Desk) -> Answer {
    desk.report("é".repeat(REPORT_MAX), None).await;
    pending().await
}

async fn fails(_: CalledOwned, _: Desk) -> Answer {
    Err(failed("the disk\u{202e} is full"))
}

fn module() -> Module {
    Module::new("org.example.steps", "Steps", "1.0.0", "MIT")
        .call(info("steps"), steps)
        .call(info("waits"), waits)
        .call(info("fails"), fails)
}

fn called(name: &str) -> CalledOwned {
    CalledOwned {
        name: name.into(),
        clicked: ClickedOwned::Nothing,
        settings: vec![],
    }
}

/// The error of the module, not of a link.
fn fault(answer: Result<CallDoneOwned, CallError<CallFaultOwned>>) -> CallFaultOwned {
    match answer {
        Err(CallError::Api(fault)) => fault,
        other => panic!("no error of the module: {:?}", other.map_err(|error| error.to_string())),
    }
}

async fn reports(module: &Module) -> ItemStream<ReportOwned> {
    module.module().progress(&CallContext::local()).await.expect("reports")
}

#[test]
fn what_no_function_takes_is_refused_before_one_runs() {
    let module = module();
    let cx = CallContext::local();
    block_on(async {
        assert_eq!(fault(CallModule::call(&module, &cx, called("other")).await), CallFaultOwned::NoCall);
        let newer = CalledOwned { clicked: ClickedOwned::Newer(77), ..called("steps") };
        assert!(matches!(fault(CallModule::call(&module, &cx, newer).await), CallFaultOwned::Unfit { .. }));
        let settings = vec![eventfull_call_module::module_api::GroupValueOwned { group: "org.example.other".into(), value: vec![] }];
        let unasked = CalledOwned { settings, ..called("steps") };
        assert!(matches!(fault(CallModule::call(&module, &cx, unasked).await), CallFaultOwned::Unfit { .. }));
    });
}

#[test]
fn an_answer_is_cleaned_before_it_is_sent() {
    let module = module();
    let cx = CallContext::local();
    block_on(async {
        let answer = CallModule::call(&module, &cx, called("steps")).await;
        assert_eq!(answer.expect("done").said, "Three steps are done.");
        assert_eq!(fault(CallModule::call(&module, &cx, called("fails")).await), failed("the disk is full"));
    });
}

/// Each report is seen when the listener is looked at once between two steps, as a server does.
#[test]
fn every_step_is_reported_and_a_finished_call_leaves_nothing() {
    let module = module();
    let cx = CallContext::local();
    block_on(async {
        let mut listener = reports(&module).await;
        let mut seen = vec![];
        {
            let mut call = pin!(CallModule::call(&module, &cx, called("steps")));
            while poll_once(call.as_mut()).await.is_none() {
                let report = next_item(&mut listener).await.expect("the module is there").expect("a report");
                seen.push((report.text, report.done.map(|done| done.get())));
            }
        }
        let step = |n: u32, done| (format!("Step {n} of 3"), Some(done));
        assert_eq!(seen, [step(1, 333_333), step(2, 666_666), step(3, 1_000_000)]);
        // the last report of a call that is over would show at the next one
        let mut late = reports(&module).await;
        assert!(poll_once(next_item(&mut late)).await.is_none());
        assert!(poll_once(next_item(&mut listener)).await.is_none());
    });
}

#[test]
fn a_module_is_settled_once_the_function_of_a_dropped_call_is_gone() {
    let module = module();
    let cx = CallContext::local();
    let level = module.module();
    block_on(async {
        level.settled(&cx).await.expect("nothing runs");
        let mut listener = reports(&module).await;
        let mut settled = pin!(level.settled(&cx));
        {
            let mut call = pin!(CallModule::call(&module, &cx, called("waits")));
            assert!(poll_once(call.as_mut()).await.is_none());
            assert!(poll_once(settled.as_mut()).await.is_none(), "the call still runs");
            let report = next_item(&mut listener).await.expect("the module is there").expect("a report");
            assert_eq!((report.text.len(), report.done), (REPORT_MAX / 2 * 2, None));
        }
        settled.await.expect("the call is gone");
    });
}

/// A task that outlives its call says nothing at the next one.
#[test]
fn a_desk_kept_past_its_call_is_deaf() {
    let kept = std::sync::Arc::new(std::sync::Mutex::new(None));
    let place = std::sync::Arc::clone(&kept);
    let keeps = move |_: CalledOwned, desk: Desk| {
        *place.lock().expect("no test panicked") = Some(desk);
        async { done("") }
    };
    let module = Module::new("org.example.keeps", "Keeps", "1.0.0", "MIT").call(info("keeps"), keeps);
    block_on(async {
        let mut listener = reports(&module).await;
        drop(CallModule::call(&module, &CallContext::local(), called("keeps")).await);
        let desk = kept.lock().expect("no test panicked").take().expect("the desk was kept");
        desk.report("too late", None).await;
        assert!(poll_once(next_item(&mut listener)).await.is_none());
    });
}

#[test]
fn a_shape_with_an_entry_without_a_function_is_refused() {
    let good = module().entry(entry("steps"));
    let shape = good.shape().expect("a shape");
    assert_eq!(shape.serves[0].contract.crate_id, CONTRACT.id);
    let lost = good.entry(entry("lost"));
    assert_eq!(lost.shape(), Err(ModuleFault::Calls(CallsError::NoCall { entry: 1 })));
    let none = Module::new("org.example.none", "None", "1.0.0", "MIT");
    assert_eq!(none.shape(), Err(ModuleFault::Calls(CallsError::Number { len: 0 })));
    let twice = module().entry(entry("steps")).entry(entry("steps"));
    assert!(matches!(twice.shape(), Err(ModuleFault::Shape(ShapeError::Twice(_)))));
}
