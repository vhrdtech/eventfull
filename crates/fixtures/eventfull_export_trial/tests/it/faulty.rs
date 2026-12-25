//! Programs that do not answer.

use std::time::{Duration, Instant};

use eventfull_export_client::ExportProgram;
use eventfull_export_host::{ExportError, Exporter, Order, Source};
use eventfull_export_testkit::every_kind;
use eventfull_module_host::{EndReason, Ended};
use eventfull_program_testkit::Bench;
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::call::ErrorKind;

use crate::{FAULTY, started};

/// The limit of a call that is meant to be reached.
const SHORT: Duration = Duration::from_millis(300);
/// As good as never for the test, far below the contract's own limit.
const SOON: Duration = Duration::from_secs(30);

/// How the program of `bench` fails when `format` is asked to check a table.
fn check(bench: &Bench<ExportProgram>, format: &str) -> (ErrorKind, Ended) {
    let order = Order { format: format.to_owned(), ..Order::default() };
    let sources: [Box<dyn Source>; 1] = [Box::new(every_kind())];
    let cx = CallContext::local();
    match block_on(Exporter::new(&bench.program, &cx).check(&order, &sources)) {
        Err(ExportError::Call(error)) => {
            let ended = error.cause().and_then(|cause| cause.downcast_ref::<Ended>());
            (error.kind(), ended.expect("how the program ended").clone())
        }
        other => panic!("not the end of the program: {other:?}"),
    }
}

#[test]
fn a_program_that_never_answers_ends_at_the_limit() {
    let bench = started(FAULTY).map(|program| program.with_answer_max(SHORT));
    let start = Instant::now();
    let (kind, ended) = check(&bench, "stuck");
    assert!(start.elapsed() >= SHORT && start.elapsed() < SOON, "{:?}", start.elapsed());
    assert_eq!(kind, ErrorKind::DeadlineExceeded);
    assert_eq!(ended.reason, EndReason::OutOfTime { call: "check", limit: SHORT });
    assert_eq!(check(&bench, "stuck").1, ended, "nothing is called after the end");
}

#[test]
fn a_panic_of_a_format_ends_the_program_and_is_told() {
    let bench = started(FAULTY);
    let (kind, ended) = check(&bench, "panics");
    assert_eq!((kind, &ended.reason), (ErrorKind::Unavailable, &EndReason::ByItself));
    assert!(ended.said.contains("the panic of the trial"), "{}", ended.said);
}
