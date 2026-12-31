//! What modules that are called from a menu are tested with (MOD-31). For tests only: it panics where a test should fail.
#![forbid(unsafe_code)]

use std::path::Path;
use std::pin::pin;

use eventfull_call_api::{CONTRACT, CallFaultOwned, CallInfoOwned, CallModule, CalledOwned, CallsOwned, ClickedOwned};
use eventfull_call_client::CallClient;
use eventfull_call_module::{Answer, Module};
use eventfull_module_api::{GroupValueOwned, Module as ModuleLevel, ShapeOwned};
use eventfull_module_host::ShownReport;
use eventfull_program_testkit::{check_program, check_shape};
use futures_lite::future::{block_on, poll_once};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, ItemStream, next_item};
use wire_weaver::shrink_wrap::prelude::*;

/// The waits of a call that [check_stops] goes through at most.
const STOPS_MAX: usize = 1000;
/// A name no module may have for a call: it is not in the form of one.
const NO_CALL: &str = "No Call";
/// A kind of click that no version of the contract has.
const NEWER_CLICK: u32 = 1_000_000;

/// Checks what an app needs of `module` before any call: a shape it takes, and a refusal of each call it could not mean.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_calls(module: &Module) {
    let shape = module.shape().unwrap_or_else(|fault| panic!("no app takes this module: {fault}"));
    check_shape(&shape);
    block_on(refusals(module, &shape));
}

/// Checks the same of `program`, a module that is a program of its own, and that its shape file says what it does.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_calls_program(program: &Path) {
    check_program::<CallClient>(program, &CONTRACT, |client| {
        block_on(async {
            let shape = ModuleLevel::shape(&client.module(), &CallContext::local()).await;
            refusals(client, &shape.expect("the shape of the module")).await;
        });
    });
}

/// What each call of `module` must refuse.
async fn refusals(module: &impl CallModule, shape: &ShapeOwned) {
    let calls = calls_of(shape).calls;
    let nothing = CalledOwned {
        name: NO_CALL.into(),
        clicked: ClickedOwned::Nothing,
        settings: vec![],
    };
    assert_eq!(answer(module, nothing).await, Err(CallFaultOwned::NoCall), "a call that the module does not have");
    for CallInfoOwned { name, .. } in &calls {
        let newer = called(shape, name, ClickedOwned::Newer(NEWER_CLICK));
        let refused = answer(module, newer).await;
        assert!(
            matches!(refused, Err(CallFaultOwned::Unfit { .. })),
            "{name} with a click of a newer kind: {refused:?}"
        );
        let mut other = called(shape, name, ClickedOwned::Nothing);
        other.settings.push(GroupValueOwned { group: "org.example.no-group".into(), value: vec![] });
        let refused = answer(module, other).await;
        assert!(
            matches!(refused, Err(CallFaultOwned::Unfit { .. })),
            "{name} with settings it does not name: {refused:?}"
        );
    }
    let settled = module.module().settled(&CallContext::local()).await;
    settled.unwrap_or_else(|e| panic!("the module does not say that no call runs: {e}"));
}

/// The call `name` of `module` for `clicked`, with the module's default settings.
///
/// # Panics
///
/// When there is no such call.
pub fn call_of(module: &Module, name: &str, clicked: ClickedOwned) -> CalledOwned {
    let shape = module.shape().unwrap_or_else(|fault| panic!("no app takes this module: {fault}"));
    called(&shape, name, clicked)
}

fn called(shape: &ShapeOwned, name: &str, clicked: ClickedOwned) -> CalledOwned {
    let calls = calls_of(shape).calls;
    let info = calls
        .iter()
        .find(|info| info.name == name)
        .unwrap_or_else(|| panic!("the module has no call {name}"));
    let initial = |id: &String| {
        let group = shape
            .groups
            .iter()
            .find(|group| group.id == *id)
            .unwrap_or_else(|| panic!("the module has no settings {id}"));
        GroupValueOwned { group: id.clone(), value: group.initial.clone() }
    };
    CalledOwned {
        name: name.into(),
        clicked,
        settings: info.settings.iter().map(initial).collect(),
    }
}

fn calls_of(shape: &ShapeOwned) -> CallsOwned {
    let served = shape.serves.iter().find(|served| served.contract.crate_id == CONTRACT.id);
    let served = served.expect("the module serves the contract of calls");
    CallsOwned::from_ww_bytes_owned(&served.about).expect("the list of calls")
}

/// The answer of a module, whose link does not fail.
async fn answer(module: &impl CallModule, called: CalledOwned) -> Answer {
    match module.call(&CallContext::local(), called).await {
        Ok(done) => Ok(done),
        Err(CallError::Api(fault)) => Err(fault),
        Err(link) => panic!("no answer: {link}"),
    }
}

/// A call that was run.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    /// What the module answered.
    pub answer: Answer,
    /// What it reported, as an app shows it.
    pub reports: Vec<ShownReport>,
}

/// Does `called` in `module`, as [call_of] makes it, and listens to its reports.
///
/// # Panics
///
/// When a report fails.
pub fn run_call(module: &Module, called: CalledOwned) -> Ran {
    block_on(async {
        let mut listener = module.module().progress(&CallContext::local()).await.expect("the reports");
        let mut reports = vec![];
        let mut running = pin!(answer(module, called));
        let answer = core::future::poll_fn(|cx| {
            let answer = running.as_mut().poll(cx);
            // the reports of a call go out before its answer, as in a program
            let mut next = pin!(heard(&mut listener, &mut reports));
            assert!(next.as_mut().poll(cx).is_pending(), "the reports of a module never end");
            answer
        })
        .await;
        Ran { answer, reports }
    })
}

/// Takes reports for ever.
async fn heard(listener: &mut ItemStream<eventfull_module_api::ReportOwned>, reports: &mut Vec<ShownReport>) {
    while let Some(report) = next_item(listener).await {
        reports.push(ShownReport::of(report.expect("a report")));
    }
}

/// Does `called` in `module` again and again, each time cancelled one wait later, until it answers.
///
/// The module must be settled at once each time, and must answer as it does without a cancel: it keeps nothing between two calls.
///
/// # Panics
///
/// When it is not settled, or answers otherwise.
pub fn check_stops(module: &Module, called: &CalledOwned) {
    let expected = run_call(module, called.clone()).answer;
    for waits in 0..STOPS_MAX {
        let stopped = block_on(async {
            let mut call = pin!(answer(module, called.clone()));
            for _ in 0..waits {
                if let Some(answer) = poll_once(call.as_mut()).await {
                    return Some(answer);
                }
            }
            None
        });
        let settled = block_on(poll_once(module.module().settled(&CallContext::local())));
        assert!(matches!(settled, Some(Ok(()))), "cancelled after {waits} waits, the module still works");
        if let Some(answer) = stopped {
            assert_eq!(answer, expected, "after {waits} cancelled calls the module answers otherwise");
            return;
        }
    }
}
