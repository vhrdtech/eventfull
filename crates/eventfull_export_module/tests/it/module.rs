//! An export through the contract's own trait.

use eventfull_export_module::api::{
    ExportErrorOwned, ExportModule, Formats, JobId, NextOwned, RequestOwned, STEP_BYTES_MAX, ShapeOwned, StepOwned,
};
use eventfull_export_module::module_api::Shape as ModuleShape;
use eventfull_export_module::{JOBS_MAX, Module};
use futures_lite::future::block_on;
use shrink_wrap::SerializeShrinkWrapOwned;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use crate::levels::{changes, module, request};

fn api<T>(answer: Result<T, CallError<ExportErrorOwned>>) -> Result<T, ExportErrorOwned> {
    answer.map_err(|e| e.api().cloned().unwrap())
}

fn begin(module: &Module) -> Result<JobId, ExportErrorOwned> {
    api(block_on(module.begin(&CallContext::local(), request())))
}

/// Puts the pieces of `step` into `file`; whether the export is done.
fn put(step: StepOwned, file: &mut Vec<u8>) -> bool {
    assert!(step.size() <= STEP_BYTES_MAX);
    for piece in step.pieces {
        let at = usize::try_from(piece.at).unwrap();
        assert!(piece.file == 0 && at <= file.len(), "a hole before byte {at}");
        file.resize(file.len().max(at + piece.bytes.len()), 0);
        file[at..at + piece.bytes.len()].copy_from_slice(&piece.bytes);
    }
    matches!(step.next, NextOwned::Done { .. })
}

#[test]
fn an_export_goes_through_the_contract() {
    let (module, cx) = (module(), CallContext::local());
    let verdict = api(block_on(module.check(&cx, request()))).unwrap();
    assert_eq!(verdict.losses[0].text, "The format has no place for the probe.");
    let job = begin(&module).unwrap();
    let mut file = Vec::new();
    for ticks in [[1, 2], [2, 5]] {
        let step = api(block_on(module.write(&cx, job, changes(&ticks)))).unwrap();
        assert_eq!(step.next, NextOwned::Block);
        put(step, &mut file);
    }
    let step = api(block_on(module.finish(&cx, job))).unwrap();
    assert_eq!(step.next, NextOwned::Take { done_permille: Some(500) });
    put(step, &mut file);
    assert!(put(api(block_on(module.take(&cx, job))).unwrap(), &mut file));
    assert_eq!(String::from_utf8(file).unwrap(), "0004\n1 TX 1\n2 RX 1\n2 RX 1\n5 TX 1\n");
    assert_eq!(api(block_on(module.take(&cx, job))), Err(ExportErrorOwned::NoJob), "a done export is gone");
}

#[test]
fn long_output_comes_in_steps() {
    let (module, cx) = (module(), CallContext::local());
    let job = begin(&module).unwrap();
    // 11 bytes a change in a block make up to 28 bytes of text, so one block needs two steps
    let ticks: Vec<i64> = (0..90_000).map(|n| i64::MIN + n).collect();
    let step = api(block_on(module.write(&cx, job, changes(&ticks)))).unwrap();
    assert_eq!(step.next, NextOwned::Take { done_permille: None });
    let mut file = Vec::new();
    put(step, &mut file);
    let mut step = api(block_on(module.take(&cx, job))).unwrap();
    while step.next != NextOwned::Block {
        put(step, &mut file);
        step = api(block_on(module.take(&cx, job))).unwrap();
    }
    put(step, &mut file);
    assert_eq!(String::from_utf8(file).unwrap().lines().count(), 90_001);
}

#[test]
fn a_block_before_the_bytes_are_taken_ends_the_export() {
    let (module, cx) = (module(), CallContext::local());
    let job = begin(&module).unwrap();
    let ticks: Vec<i64> = (0..90_000).map(|n| i64::MIN + n).collect();
    api(block_on(module.write(&cx, job, changes(&ticks)))).unwrap();
    let refused = api(block_on(module.write(&cx, job, changes(&[1]))));
    assert!(matches!(refused, Err(ExportErrorOwned::BadBlock { .. })), "{refused:?}");
    assert_eq!(api(block_on(module.finish(&cx, job))), Err(ExportErrorOwned::NoJob));
}

#[test]
fn exports_run_side_by_side_up_to_a_limit() {
    let (module, cx) = (module(), CallContext::local());
    let jobs: Vec<JobId> = (0..JOBS_MAX).map(|_| begin(&module).unwrap()).collect();
    assert_eq!(begin(&module), Err(ExportErrorOwned::Busy { jobs_max: JOBS_MAX }));
    block_on(module.cancel(&cx, jobs[3])).unwrap();
    begin(&module).unwrap();
}

#[test]
fn a_request_the_format_does_not_take_is_refused_with_a_reason() {
    let refused = |change: fn(&mut RequestOwned)| {
        let mut request = request();
        change(&mut request);
        api(block_on(module().check(&CallContext::local(), request))).unwrap_err().to_string()
    };
    assert_eq!(refused(|r| r.format = "csv".into()), "the module has no such format");
    assert_eq!(refused(|r| r.tracks.clear()), "An export has 1 to 1024 tracks, not 0.");
    let twice = refused(|r| r.tracks.extend_from_within(..));
    assert_eq!(twice, "Level changes takes at most 1 track of digital signals, not 2.");
    let buses = refused(|r| r.tracks[0].shape = ShapeOwned::CanFrames { buses: vec!["A".into()], frames: None });
    assert_eq!(buses, "Level changes does not take CAN frames.");
    assert_eq!(refused(|r| r.tracks[0].clock.ticks_per_second.num = 0), "The clock is not above 0.");
}

#[test]
fn the_shape_is_one_a_host_accepts() {
    let shape = module().shape().unwrap();
    let bytes = shape.to_ww_bytes_owned().unwrap();
    let read = ModuleShape::read(&bytes).unwrap();
    let formats = Formats::of(&read).unwrap();
    assert_eq!(formats.formats.iter().next().unwrap().unwrap().id, "levels");
    assert_eq!(shape.groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), ["eventfull.text"]);
}

#[test]
fn the_example_keeps_the_contract() {
    eventfull_export_testkit::check_module(&module());
}
