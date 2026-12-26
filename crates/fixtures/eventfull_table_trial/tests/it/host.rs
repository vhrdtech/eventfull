//! What a host catches of modules that break the contract.

use core::ops::ControlFlow;
use core::sync::atomic::{AtomicU32, Ordering};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use eventfull_reader_module::api::{FileHeadOwned, FileInfoOwned, ReaderModuleDyn, RequestOwned as ReadRequest};
use eventfull_reader_module::value;
use eventfull_step_module::api::{FindingsOwned, PlanOwned, RequestOwned, StepInfoOwned, StepModuleDyn};
use eventfull_step_module::tables::JobErrorOwned;
use eventfull_step_module::{Desk, Module, Result as StepResult, Step, Work, share};
use eventfull_table_host::{Opening, OwnError, Progress, RowSource, RunError, Stepper, recognise};
use eventfull_table_testkit::{read_all, run_step};
use eventfull_table_trial::{CountsSettings, Lie, LyingReaders, LyingSteps, ScaleSettings, faulty_readers, faulty_steps, readers, steps};
use exact_units::Bytes;
use futures_lite::future::block_on;
use wire_weaver::CallContext;

use crate::{cells, file, request};

/// How the step `id` of `module` ends on the test's curve.
fn run(module: &dyn StepModuleDyn, infos: Vec<StepInfoOwned>, id: &str) -> RunError {
    let info = infos.into_iter().find(|info| info.id == id).unwrap();
    let settings = if id == "scale" {
        vec![value(&ScaleSettings::default()).unwrap()]
    } else {
        vec![]
    };
    let cells = cells(info.inputs[0].needs.len());
    run_step(module, &info, &request(&info, settings), &[cells], 2).unwrap_err()
}

fn is_faulty(error: &RunError) -> bool {
    matches!(error, RunError::Module(JobErrorOwned::Failed { reason }) if reason.starts_with("The module is faulty"))
}

#[test]
fn a_step_that_lies_is_told_and_cancelled() {
    for lie in [Lie::OtherTable, Lie::DoneEarly, Lie::NeverDone, Lie::NotThere] {
        let module = LyingSteps::new(lie);
        let error = run(&module, steps().steps().steps, "scale");
        assert!(matches!(error, RunError::Answer(_)) && error.is_fault_of_module(), "{lie:?}: {error:?}");
        // a plan that is wrong is told before any job begins
        assert_eq!(module.cancelled(), usize::from(lie != Lie::NotThere), "{lie:?}");
    }
}

#[test]
fn a_reader_that_lies_is_told_and_cancelled() {
    let info = &readers().readers().readers[0];
    let settings = || vec![value(&CountsSettings::default()).unwrap()];
    for lie in [Lie::OtherTable, Lie::DoneEarly, Lie::NeverDone, Lie::NotThere] {
        let module = LyingReaders::new(lie);
        let error = read_all(&module, info, "a.cnt", &file(), settings()).unwrap_err();
        assert!(matches!(error, RunError::Answer(_)), "{lie:?}: {error:?}");
        assert_eq!(module.cancelled(), 1, "{lie:?}");
    }
    let file = file();
    let head = FileHeadOwned {
        file: FileInfoOwned { name: "a.cnt".into(), size: file.len() as u64 },
        head: file,
    };
    let module = LyingReaders::new(Lie::NotThere);
    let guesses = block_on(recognise(&module, &CallContext::local(), core::slice::from_ref(info), &head));
    assert!(matches!(guesses, Err(RunError::Answer(_))), "{guesses:?}");
}

/// What an author does wrong never leaves the module as an answer.
#[test]
fn the_kit_catches_its_own_author() {
    let module = faulty_steps();
    for id in ["waits", "elsewhere", "idle"] {
        let error = run(&module, module.steps().steps, id);
        assert!(is_faulty(&error), "{id}: {error:?}");
    }
    let module = faulty_readers();
    for id in ["waits", "idle", "greedy"] {
        let infos = module.readers().readers;
        let info = infos.iter().find(|info| info.id == id).unwrap();
        let error = read_all(&module, info, "a", &file(), vec![]).unwrap_err();
        assert!(is_faulty(&error), "{id}: {error:?}");
    }
}

#[test]
fn a_panic_of_a_step_ends_its_job_alone() {
    let module = faulty_steps();
    let infos = || module.steps().steps;
    for _ in 0..20 {
        assert!(catch_unwind(AssertUnwindSafe(|| run(&module, infos(), "panics"))).is_err());
    }
    let error = run(&module, infos(), "waits");
    assert!(is_faulty(&error), "the jobs of a panic keep their place: {error:?}");
}

#[test]
fn a_result_has_a_limit() {
    let module = faulty_steps();
    let info = module.steps().steps.into_iter().find(|info| info.id == "endless").unwrap();
    let cx = CallContext::local();
    let stepper = Stepper::new(&module, &cx, &info).bytes_max(Bytes::new(1 << 20));
    let request = request(&info, vec![]);
    let plan = block_on(stepper.check(&request)).unwrap();
    let mut sources: [Box<dyn RowSource>; 1] = [Box::new(Some(cells(1)))];
    let mut bytes = 0;
    let mut sink = |block: eventfull_step_module::tables::BlockOwned| {
        bytes += block.size();
        Ok::<(), OwnError>(())
    };
    let goes_on = |_: Progress| ControlFlow::Continue(());
    let error = block_on(stepper.run(&request, &plan, &mut sources, &mut sink, &goes_on)).unwrap_err();
    assert!(matches!(error, RunError::TooMuch { max } if max == 1 << 20), "{error:?}");
    assert!(bytes <= 1 << 20, "{bytes}");
}

/// The app's own errors come back as they are, and the job is cancelled.
#[test]
fn a_source_or_a_sink_that_fails_ends_the_run() {
    let module = steps();
    let info = &module.steps().steps[0];
    let request = request(info, vec![value(&ScaleSettings::default()).unwrap()]);
    let cx = CallContext::local();
    let stepper = Stepper::new(&module, &cx, info);
    let plan = block_on(stepper.check(&request)).unwrap();
    let goes_on = |_: Progress| ControlFlow::Continue(());
    let run = |source: Box<dyn RowSource>, sink: &mut dyn eventfull_table_host::RowSink| {
        block_on(stepper.run(&request, &plan, &mut [source], sink, &goes_on)).unwrap_err()
    };
    let fails = || Err::<Option<_>, OwnError>("the disk is gone".into());
    let error = run(Box::new(fails), &mut |_| Ok::<(), OwnError>(()));
    assert!(matches!(&error, RunError::Source(e) if e.to_string() == "the disk is gone"), "{error:?}");
    let error = run(Box::new(Some(cells(2))), &mut |_| Err::<(), OwnError>("the disk is full".into()));
    assert!(matches!(&error, RunError::Sink(e) if e.to_string() == "the disk is full"), "{error:?}");
    let error = run(Box::new(None), &mut |_| Ok::<(), OwnError>(()));
    assert!(matches!(error, RunError::Request(_)), "fewer rows than the request said: {error:?}");
}

#[test]
fn a_file_that_got_shorter_is_the_apps_error() {
    let module = readers();
    let info = &module.readers().readers[0];
    let whole = file();
    let request = ReadRequest {
        reader: info.id.clone(),
        file: FileInfoOwned { name: "a.cnt".into(), size: whole.len() as u64 },
        settings: vec![value(&CountsSettings::default()).unwrap()],
    };
    let cx = CallContext::local();
    let module: &dyn ReaderModuleDyn = &module;
    let error = block_on(async {
        let mut opening = Opening::new(module, &cx, info, request).await.unwrap();
        let goes_on = |_: Progress| ControlFlow::Continue(());
        opening.found(&mut &whole[..10], &goes_on).await.unwrap_err()
    });
    assert!(matches!(error, RunError::Source(_)), "{error:?}");
}

/// A step that does its longest work after it said how far it is, and notes what the app was told by then.
struct LongEnd {
    told: Arc<AtomicU32>,
    by_then: Arc<AtomicU32>,
}

impl Step for LongEnd {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            settings: vec![],
            drawn: vec![],
            ..steps().steps().steps.remove(0)
        }
    }

    fn check(&self, _: &RequestOwned) -> StepResult<PlanOwned> {
        Ok(PlanOwned { tables: vec![], notes: vec![] })
    }

    fn run(&self, _: RequestOwned, mut desk: Desk) -> Work<StepResult<FindingsOwned>> {
        let (told, by_then) = (Arc::clone(&self.told), Arc::clone(&self.by_then));
        Box::pin(async move {
            desk.numbers(1000).await?;
            desk.rest(Some(share(0.25))).await;
            by_then.store(told.load(Ordering::Relaxed), Ordering::Relaxed);
            Ok(FindingsOwned::default())
        })
    }
}

#[test]
fn how_far_a_step_is_is_told_before_its_next_piece_of_work() {
    let (told, by_then) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
    let step = LongEnd { told: Arc::clone(&told), by_then: Arc::clone(&by_then) };
    let module = Module::new("org.example.steps", "Steps", "1.0.0", "MIT").step(step);
    let info = &module.steps().steps[0];
    let request = request(info, vec![]);
    let cx = CallContext::local();
    let stepper = Stepper::new(&module, &cx, info);
    let plan = block_on(stepper.check(&request)).unwrap();
    let mut sources: [Box<dyn RowSource>; 1] = [Box::new(Some(cells(info.inputs[0].needs.len())))];
    let pace = |progress: Progress| {
        told.store(progress.done.map_or(0, |done| done.get()), Ordering::Relaxed);
        ControlFlow::Continue(())
    };
    let mut sink = |_| Ok::<(), OwnError>(());
    block_on(stepper.run(&request, &plan, &mut sources, &mut sink, &pace)).unwrap();
    assert_eq!(by_then.load(Ordering::Relaxed), share(0.25).get());
}
