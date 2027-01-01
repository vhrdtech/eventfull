//! What comes of a file in turns, and how long a turn is.

use core::cell::Cell;
use core::ops::ControlFlow;
use core::pin::pin;
use core::sync::atomic::Ordering;
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use std::sync::Arc;

use eventfull_feed_api::Limits;
use eventfull_feed_store::StoreRecordings;
use eventfull_reader_module::api::{
    FileInfoOwned, FoundOwned, ReaderModuleDyn, RecordingOwned, RequestOwned, WantedOwned, WantedRecordingOwned,
};
use eventfull_reader_module::value;
use eventfull_store::{MemoryBound, RunOptions, Store, StoreOptions};
use eventfull_table_host::{FeedLink, Opening, OwnError, Progress, RecordingSink, RunError, TURN};
use eventfull_takes_trial::{
    DIGEST, LEVELS, SIGNALS_DIGEST, TakesSettings, digest, made, made_signals, record, recorded, signals_digest, takes, takes_file,
};
use exact_units::Bytes;
use wasm_bindgen_test::wasm_bindgen_test;
use web_time::Instant;
use wire_weaver::CallContext;

use crate::slow::{CALL, SlowSink, slow};

fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).unwrap())
}

fn recordings(store: &Arc<Store>) -> StoreRecordings {
    let begin = |recording: &RecordingOwned| Ok((record(&format!("one, {}", recording.name)), RunOptions::deterministic()));
    StoreRecordings::new(Arc::clone(store), "one", begin)
}

/// Everything of a file.
fn all(found: &FoundOwned) -> WantedOwned {
    let tracks = |found: &RecordingOwned| found.tracks.iter().map(|track| track.def.number).collect();
    let recordings = (0..).zip(&found.recordings);
    WantedOwned {
        parts: (0..).take(found.parts.len()).collect(),
        recordings: recordings
            .map(|(recording, found)| WantedRecordingOwned { recording, tracks: tracks(found) })
            .collect(),
    }
}

/// Reads all of `file` in turns of `time` by the clock `now`, as an app does on the thread of its page.
async fn read(
    module: &dyn ReaderModuleDyn,
    link: &FeedLink<'_>,
    mut file: &[u8],
    sink: &mut impl RecordingSink,
    now: impl Fn() -> Duration + Send + Sync + 'static,
    time: Duration,
    pace: &dyn Fn(Progress) -> ControlFlow<()>,
) -> Result<(), RunError> {
    let cx = CallContext::local();
    let request = RequestOwned {
        reader: "takes".to_owned(),
        file: FileInfoOwned { name: "a.take".to_owned(), size: file.len() as u64 },
        settings: vec![value(&TakesSettings::default()).unwrap()],
    };
    let info = takes().readers().readers.remove(0);
    let opening = Opening::new(module, &cx, &info, request).await?;
    let mut opening = opening.feed_link(link).store_here().in_turns(now, time);
    let found = opening.found(&mut file, pace).await?;
    let mut rows = |_| Ok::<(), OwnError>(());
    opening.read(all(&found)).await?.run(&mut file, &mut rows, sink, pace).await?;
    Ok(())
}

/// Polls `job` as a page does, once for each turn. What came, and how long each turn took by `now`.
fn turns<T>(job: impl Future<Output = T>, now: impl Fn() -> Duration) -> (T, Vec<Duration>) {
    let mut job = pin!(job);
    // nobody is woken: a job in turns goes on whenever it is polled
    let mut cx = Context::from_waker(Waker::noop());
    let mut turns = vec![];
    loop {
        let begun = now();
        let polled = job.as_mut().poll(&mut cx);
        turns.push(now().saturating_sub(begun));
        if let Poll::Ready(ended) = polled {
            return (ended, turns);
        }
        assert!(turns.len() < 1_000_000, "the job stands still");
    }
}

fn goes_on(_: Progress) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

/// A turn is over once its time is, and the step that it is in then is the last one.
#[wasm_bindgen_test(unsupported = test)]
fn no_turn_is_longer_than_its_time_by_more_than_one_call() {
    let file = takes_file(&LEVELS, &made());
    let module = slow();
    let link = FeedLink::in_app(|request, carrier| module.module.attach(request, carrier));
    let link = link.with_limits(Limits { frame: Bytes::new(64 << 10), ..Limits::DEFAULT });
    let mut before = usize::MAX;
    for time in [0, 1, 4, 16, 100_000] {
        let (store, clock) = (memory(), module.clock.clone());
        let mut sink = SlowSink { sink: recordings(&store), clock: clock.clone() };
        let now = move || Duration::from_millis(clock.now());
        let job = read(&module, &link, &file, &mut sink, now.clone(), Duration::from_millis(time), &goes_on);
        let (ended, turns) = turns(job, now);
        ended.unwrap();
        assert_eq!(digest(&store, sink.sink.stored()).unwrap(), DIGEST, "turns of {time} ms: another result");
        // a turn that is not over at `time` - 1 may begin one more call
        let longest = turns.iter().max().unwrap().as_millis();
        assert!(longest <= u128::from((time + CALL - 1).max(CALL)), "turns of {time} ms: one took {longest} ms");
        assert!(turns.len() < before || time == 1, "turns of {time} ms: {} of them", turns.len());
        before = turns.len();
    }
    assert_eq!(before, 2, "a job begins with a rest, and goes to its end where a turn is long enough");
}

/// By the clock of the page, with the turns of an app. How long they are is told, and decides nothing.
#[wasm_bindgen_test(unsupported = test)]
fn a_page_gets_the_runs_that_a_program_gives() {
    let file = takes_file(&LEVELS, &made());
    let (module, store) = (takes(), memory());
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let mut sink = recordings(&store);
    let began = Instant::now();
    let now = move || began.elapsed();
    let (ended, turns) = turns(read(&module, &link, &file, &mut sink, now, TURN, &goes_on), now);
    ended.unwrap();
    assert_eq!(digest(&store, sink.stored()).unwrap(), DIGEST);
    let (count, longest) = (turns.len(), turns.iter().max().unwrap());
    let said = format!("{} bytes in {count} turns of {TURN:?}, the longest {longest:?}", file.len());
    #[cfg(target_family = "wasm")]
    wasm_bindgen_test::console_log!("{said}");
    #[cfg(not(target_family = "wasm"))]
    println!("{said}");
}

/// A page and a program are both held to what the file says, and so to each other.
#[wasm_bindgen_test(unsupported = test)]
fn a_page_gets_the_signals_that_the_file_has() {
    let file = takes_file(&[], &[made_signals(12_000)]);
    let (module, store) = (takes(), memory());
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let mut sink = recordings(&store);
    let began = Instant::now();
    let now = move || began.elapsed();
    let (ended, _) = turns(read(&module, &link, &file, &mut sink, now, TURN, &goes_on), now);
    ended.unwrap();
    let recorded = recorded(&store, sink.stored().first().unwrap()).unwrap();
    assert_eq!(signals_digest(&recorded).unwrap(), SIGNALS_DIGEST);
}

/// A stop between two turns is heard in the next one, and the module and the store hear of it.
#[wasm_bindgen_test(unsupported = test)]
fn a_job_in_turns_is_stopped_between_two_of_them() {
    let file = takes_file(&LEVELS, &made());
    let module = slow();
    let link = FeedLink::in_app(|request, carrier| module.module.attach(request, carrier));
    for (cancelled, stop_at) in (1..).zip([3, 20, 60]) {
        let (store, clock) = (memory(), module.clock.clone());
        let mut sink = SlowSink { sink: recordings(&store), clock: clock.clone() };
        let stops = Cell::new(false);
        let pace = |_: Progress| {
            if stops.get() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let now = move || Duration::from_millis(clock.now());
        let mut polls = 0;
        let ended = {
            let mut reading = pin!(read(&module, &link, &file, &mut sink, now, TURN, &pace));
            let mut cx = Context::from_waker(Waker::noop());
            loop {
                if let Poll::Ready(ended) = reading.as_mut().poll(&mut cx) {
                    break ended;
                }
                polls += 1;
                stops.set(polls >= stop_at);
            }
        };
        let error = ended.expect_err("it was stopped");
        assert!(matches!(error, RunError::Stopped), "{error:?}");
        assert!(polls <= stop_at + 2, "stopped at turn {stop_at}, over at turn {polls}");
        assert_eq!(module.cancelled.load(Ordering::Relaxed), cancelled);
        assert_eq!(sink.sink.stored(), [], "{stop_at}");
        assert_eq!(StoreRecordings::left_over(&store, |_| true).unwrap(), [], "{stop_at}");
    }
}
