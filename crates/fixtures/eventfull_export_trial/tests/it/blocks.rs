//! Recorded blocks through a program, and through the same format in the app.

use std::io::Cursor;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eventfull_export_client::ExportProgram;
use eventfull_export_host::{BlockModule, BlockSource, ExportError, Exporter, Order, Output, Pace, Recording, SourceError};
use eventfull_export_module::Items;
use eventfull_export_module::api::{ExportErrorOwned, Parts, TrackOwned};
use eventfull_export_testkit::{StoredTrack, Take, check_blocks, on, order};
use eventfull_export_trial::trial;
use eventfull_module_host::{EndReason, Ended};
use eventfull_store::{MemoryBound, Store, StoreOptions};
use wire_weaver::CallContext;

use crate::{FAULTY, TRIAL, started};

/// The limit of a call that is meant to be reached.
const SHORT: Duration = Duration::from_millis(300);
/// The numbers of a run that takes many blocks.
const NUMBERS: usize = 400_000;

fn run<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(work)
}

/// The files `module` writes of `source`; the last step is told by `pace`.
async fn export(
    module: &dyn BlockModule,
    format: &str,
    files: usize,
    source: impl BlockSource,
    pace: Pace<'_>,
) -> Result<Vec<Vec<u8>>, ExportError> {
    let cx = CallContext::local();
    let order = if format == "sigmf" {
        order(&trial(), format, "Test")
    } else {
        Order { format: format.to_owned(), ..Order::default() }
    };
    let mut files = vec![Cursor::new(Vec::new()); files];
    let outputs = files.iter_mut().map(|file| -> Box<dyn Output + '_> { Box::new(file) }).collect();
    let mut sources: [Box<dyn BlockSource + '_>; 1] = [Box::new(source)];
    let exporter = Exporter::new(module.calls(), &cx).over_blocks(module).with_idle_max(Duration::from_secs(2));
    exporter.export_to(&order, &mut sources, outputs, pace).await?;
    Ok(files.into_iter().map(Cursor::into_inner).collect())
}

/// The pair of SigMF.
async fn sigmf(module: &dyn BlockModule, source: impl BlockSource) -> Result<Vec<Vec<u8>>, ExportError> {
    export(module, "sigmf", 2, source, &on).await
}

fn noise() -> Vec<i16> {
    let mut x = 0x2545_f491_4f6c_dd1d_u64;
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 50) as i16
    };
    (0..NUMBERS).map(next).collect()
}

/// Two runs of I/Q pairs, a gap in the first.
fn long() -> Take {
    let noise = noise();
    let (first, second) = noise.split_at(NUMBERS / 2);
    let runs = vec![
        vec![(0, first.to_vec().into()), (200_000_000, second.to_vec().into())],
        vec![(400_000_000, first.to_vec().into())],
    ];
    Take {
        chunk: 5000,
        runs,
        ..Take::of(Parts::Iq, 1, 1_000_000, Vec::<i16>::new())
    }
}

/// A recording in a file, whose track has a file of its own.
fn on_disk(folder: &Path) -> (PathBuf, StoredTrack) {
    let file = folder.join("run.wwt");
    let store = Arc::new(Store::open(&file, StoreOptions::deterministic()).unwrap());
    let runs = vec![vec![(0, noise().into())]];
    let take = Take {
        is_own_file: true,
        chunk: 5000,
        runs,
        ..Take::of(Parts::Iq, 1, 1_000_000, Vec::<i16>::new())
    };
    let track = take.record(&store);
    (file, track)
}

/// Exports `track` in the app and through the program, which must fail alike, and gives what is told.
fn fails_both_ways(track: &StoredTrack) -> String {
    let bench = started(TRIAL);
    let near = run(sigmf(&trial(), track.clone())).expect_err("in the app").to_string();
    let far = run(sigmf(&bench.program, track.clone())).expect_err("through a program").to_string();
    assert_eq!(near, far);
    far
}

/// The same where it must succeed.
fn writes_both_ways(track: &StoredTrack) -> Vec<Vec<u8>> {
    let bench = started(TRIAL);
    let near = run(sigmf(&trial(), track.clone())).unwrap();
    let far = run(sigmf(&bench.program, track.clone())).unwrap();
    let is_same = near == far;
    assert!(is_same, "the program writes other files than the app");
    near
}

#[test]
fn a_program_keeps_the_contract_of_blocks() {
    check_blocks(&started(TRIAL).program);
}

#[test]
fn a_program_writes_what_the_format_writes_in_the_app() {
    let files = writes_both_ways(&long().in_memory());
    let noise = noise();
    let want: Vec<u8> = noise.iter().chain(noise.iter().take(NUMBERS / 2)).flat_map(|value| value.to_le_bytes()).collect();
    assert!(files.first().is_some_and(|data| *data == want));
}

#[test]
fn two_exports_go_through_one_program_at_once() {
    let bench = started(TRIAL);
    let (one, two) = (long().in_memory(), Take { chunk: 700, ..long() }.in_memory());
    let (one, two) = run(async { futures_lite::future::zip(sigmf(&bench.program, one), sigmf(&bench.program, two)).await });
    let is_same = one.unwrap() == two.unwrap();
    assert!(is_same, "two exports of the same samples differ");
}

/// A module opens the streams of a feed only when none of its calls runs. Two calls for bytes wait there all the time, so an
/// attach stood for 5 to 60 s before the program kept them off while a feed opens.
#[test]
fn calls_that_wait_keep_no_feed_from_opening() {
    let bench = started(TRIAL).map(|program| program.with_answer_max(Duration::from_secs(10)));
    let stretch = |run: i64| vec![(run * 1_000_000, vec![7_i16; 200].into())];
    let take = Take { runs: (0..12).map(stretch).collect(), ..long() };
    let (one, two) = (take.in_memory(), take.in_memory());
    let (one, two) = run(async { futures_lite::future::zip(sigmf(&bench.program, one), sigmf(&bench.program, two)).await });
    for files in [one, two] {
        assert_eq!(files.unwrap().first().map(Vec::len), Some(12 * 400));
    }
}

#[test]
fn a_pruned_recording_fails_unless_it_was_counted() {
    let folder = tempfile::tempdir().unwrap();
    let (_file, mut track) = on_disk(folder.path());
    let (of_run, id) = track.run(0);
    track.store.prune_track(of_run, id).unwrap();
    let told = fails_both_ways(&track);
    let range = format!("frames 0 to {}", NUMBERS / 2 - 1);
    assert!(told.contains("a part of the recording was deleted") && told.contains(&range), "{told}");
    let (frames, missing, ..) = track.shape();
    *missing = *frames;
    let files = writes_both_ways(&track);
    assert_eq!(files.first().map(Vec::len), Some(0), "all of it is missing, and the request said so");
}

#[test]
fn a_damaged_block_fails_unless_it_was_counted() {
    let folder = tempfile::tempdir().unwrap();
    let (file, mut track) = on_disk(folder.path());
    track.store = Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).unwrap());
    let largest = files_in(folder.path()).into_iter().max_by_key(|path| path.metadata().unwrap().len()).unwrap();
    let mut bytes = std::fs::read(&largest).unwrap();
    let middle = bytes.len() / 2;
    let damaged = bytes.get_mut(middle).expect("a file with bytes");
    *damaged ^= 0x10;
    std::fs::write(&largest, bytes).unwrap();
    track.store = Arc::new(Store::open(&file, StoreOptions::deterministic()).unwrap());
    let told = fails_both_ways(&track);
    assert!(told.contains("a block of the recording is damaged"), "{told}");
    assert!(
        told.contains("the recording lacks frames ") && !told.contains("frames 0 to"),
        "only its own frames: {told}"
    );
    *track.shape().1 = Some(5000);
    let files = writes_both_ways(&track);
    assert_eq!(files.first().map(Vec::len), Some((NUMBERS - 10_000) * 2), "one block of 5000 pairs is left out");
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let paths = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    paths.flat_map(|path| if path.is_dir() { files_in(&path) } else { vec![path] }).collect()
}

#[test]
fn a_stop_ends_the_export_and_the_program_goes_on() {
    let bench = started(TRIAL);
    let asked = std::cell::Cell::new(0);
    let pace = |_| {
        asked.set(asked.get() + 1);
        if asked.get() > 3 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let track = long().in_memory();
    let stopped = run(export(&bench.program, "sigmf", 2, track.clone(), &pace));
    assert!(matches!(stopped, Err(ExportError::Stopped)), "{stopped:?}");
    assert!(run(sigmf(&bench.program, track)).is_ok(), "the next export of the same program");
}

/// A source that does not read.
struct Broken(TrackOwned);

impl BlockSource for Broken {
    fn track(&self) -> &TrackOwned {
        &self.0
    }
    fn blocks(&mut self, _: usize) -> Result<Recording, SourceError> {
        Err("the disk is gone".into())
    }
    fn items(&mut self, _: usize) -> Result<Items, SourceError> {
        Err("the disk is gone".into())
    }
}

#[test]
fn an_error_of_the_source_is_told_as_it_is() {
    let bench = started(TRIAL);
    for module in [&trial() as &dyn BlockModule, &bench.program] {
        let failed = run(sigmf(module, Broken(long().in_memory().track)));
        assert!(matches!(&failed, Err(ExportError::Source(e)) if e.to_string() == "the disk is gone"), "{failed:?}");
    }
}

/// How an export of a long recording fails in `format` of the faulty program.
fn fault(program: &ExportProgram, format: &str) -> ExportError {
    run(export(program, format, 1, long().in_memory(), &on)).expect_err("a format that breaks the contract")
}

#[test]
fn a_program_that_lies_about_its_file_is_not_believed() {
    let bench = started(FAULTY);
    let told = |format| match fault(&bench.program, format) {
        ExportError::Answer(what) => what,
        other => panic!("{format}: {other:?}"),
    };
    assert!(told("blocks-early").contains("before its last block"));
    assert!(told("blocks-idle").contains("stopped to take blocks"));
    let flood = told("blocks-floods");
    assert!(flood.contains("far more than its rows"), "{flood}");
}

#[test]
fn a_program_that_never_gives_bytes_ends_at_the_limit() {
    let bench = started(FAULTY).map(|program| program.with_answer_max(SHORT));
    let ended = ended(&fault(&bench.program, "blocks-stuck"));
    assert!(matches!(ended.reason, EndReason::OutOfTime { limit: SHORT, .. }), "{ended}");
}

#[test]
fn a_panic_over_blocks_ends_the_program_and_is_told() {
    let bench = started(FAULTY);
    let ended = ended(&fault(&bench.program, "blocks-panics"));
    assert!(ended.said.contains("the panic of the trial"), "{}", ended.said);
}

fn ended(error: &ExportError) -> Ended {
    let ExportError::Call(call) = error else {
        panic!("not the end of the program: {error:?}")
    };
    call.cause()
        .and_then(|cause| cause.downcast_ref::<Ended>())
        .unwrap_or_else(|| panic!("no word of the end: {call:?}"))
        .clone()
}

/// The error of the contract reads as before, whichever way the samples go.
#[test]
fn a_request_for_the_other_way_is_refused() {
    let mut track = long().in_memory();
    track.track.shape = eventfull_export_testkit::clip(eventfull_export_module::api::Stored::I16).track.shape;
    let refused = run(sigmf(&trial(), track));
    assert!(matches!(refused, Err(ExportError::Module(ExportErrorOwned::Unfit { .. }))), "{refused:?}");
}
